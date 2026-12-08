use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer};

use super::{build_agent, PollError};
use crate::diagnose;
use crate::models::{UsageData, UsageSection};

/// Connect-RPC endpoint that Devin CLI and Devin Desktop query for account quota.
const DEVIN_STATUS_URL: &str =
    "https://server.codeium.com/exa.seat_management_pb.SeatManagementService/GetUserStatus";
/// Environment variable read by the Devin CLI when authenticating with a Windsurf key.
const API_KEY_ENVIRONMENT: &str = "WINDSURF_API_KEY";
const CLI_CREDENTIALS_KEY: &str = "windsurf_api_key";
const STATE_DB_AUTH_KEY: &str = "windsurfAuthStatus";
const USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));
const DEVIN_IDE_NAME: &str = "devin";
const DEVIN_IDE_VERSION: &str = "1.108.2";

#[derive(Debug, Deserialize)]
struct WindsurfAuthStatus {
    #[serde(default, rename = "apiKey")]
    api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UserStatusResponse {
    #[serde(default, rename = "userStatus")]
    user_status: Option<UserStatus>,
    #[serde(default, rename = "planInfo")]
    plan_info: Option<PlanInfo>,
}

#[derive(Debug, Deserialize)]
struct UserStatus {
    #[serde(default, rename = "planStatus")]
    plan_status: Option<PlanStatus>,
}

#[derive(Debug, Deserialize)]
struct PlanStatus {
    #[serde(default, rename = "planInfo")]
    plan_info: Option<PlanInfo>,
    #[serde(
        default,
        rename = "dailyQuotaRemainingPercent",
        deserialize_with = "deserialize_optional_f64"
    )]
    daily_quota_remaining_percent: Option<f64>,
    #[serde(
        default,
        rename = "weeklyQuotaRemainingPercent",
        deserialize_with = "deserialize_optional_f64"
    )]
    weekly_quota_remaining_percent: Option<f64>,
    #[serde(
        default,
        rename = "dailyQuotaResetAtUnix",
        deserialize_with = "deserialize_optional_unix_secs"
    )]
    daily_quota_reset_at_unix: Option<u64>,
    #[serde(
        default,
        rename = "weeklyQuotaResetAtUnix",
        deserialize_with = "deserialize_optional_unix_secs"
    )]
    weekly_quota_reset_at_unix: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct PlanInfo {
    #[serde(default, rename = "hideDailyQuota")]
    hide_daily_quota: bool,
    #[serde(default, rename = "hideWeeklyQuota")]
    hide_weekly_quota: bool,
}

struct KeyCandidate {
    source: String,
    key: String,
}

pub(super) fn poll_devin() -> Result<UsageData, PollError> {
    let candidates = key_candidates();
    if candidates.is_empty() {
        diagnose::log(
            "Devin usage poll failed: no Devin sign-in found (sign in to Devin Desktop or run 'devin auth login')",
        );
        return Err(PollError::NoCredentials);
    }

    let mut last_error = PollError::AuthRequired;
    for candidate in &candidates {
        match fetch_devin_usage(&candidate.key) {
            Ok(usage) => return Ok(usage),
            Err(
                error @ (PollError::AuthRequired
                | PollError::HttpStatus(403 | 404)
                | PollError::UnexpectedResponse),
            ) => {
                diagnose::log(format!(
                    "Devin rejected or returned no quota for the login from {}: {error:?}",
                    candidate.source
                ));
                last_error = error;
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

/// Fingerprints only: secrets are hashed and files reduced to size and write time.
pub(super) fn credential_watch_snapshot(_all_sources: bool) -> Vec<String> {
    let mut entries = Vec::new();
    entries.push(match non_empty_environment(API_KEY_ENVIRONMENT) {
        Some(value) => secret_signature(API_KEY_ENVIRONMENT, &value),
        None => format!("{API_KEY_ENVIRONMENT}|missing"),
    });
    if let Some(path) = cli_credentials_path() {
        entries.push(path_signature("devin-cli", &path));
    }
    for (label, path) in state_db_paths() {
        entries.push(path_signature(label, &path));
        entries.push(path_signature(&format!("{label}-wal"), &wal_path(&path)));
    }
    entries
}

fn key_candidates() -> Vec<KeyCandidate> {
    let environment = non_empty_environment(API_KEY_ENVIRONMENT).map(|key| KeyCandidate {
        source: format!("environment variable {API_KEY_ENVIRONMENT}"),
        key,
    });
    let cli = cli_credentials_path().into_iter().filter_map(|path| {
        let key = read_cli_credentials_key(&path)?;
        Some(KeyCandidate {
            source: path.display().to_string(),
            key,
        })
    });
    let desktop = state_db_paths().into_iter().filter_map(|(label, path)| {
        let key = read_state_db_key(label, &path)?;
        Some(KeyCandidate {
            source: path.display().to_string(),
            key,
        })
    });

    let mut candidates: Vec<KeyCandidate> = Vec::new();
    for candidate in environment.into_iter().chain(cli).chain(desktop) {
        if is_usable_token(&candidate.key)
            && !candidates
                .iter()
                .any(|existing| existing.key == candidate.key)
        {
            candidates.push(candidate);
        }
    }
    candidates
}

fn cli_credentials_path() -> Option<PathBuf> {
    crate::known_folders::roaming_app_data_dir()
        .map(|roaming| roaming.join("devin").join("credentials.toml"))
}

fn state_db_paths() -> Vec<(&'static str, PathBuf)> {
    let Some(roaming) = crate::known_folders::roaming_app_data_dir() else {
        return Vec::new();
    };
    [
        ("devin-desktop", "devin"),
        ("devin-next", "Devin - Next"),
        ("windsurf", "Windsurf"),
    ]
    .into_iter()
    .map(|(label, folder)| {
        (
            label,
            roaming
                .join(folder)
                .join("User")
                .join("globalStorage")
                .join("state.vscdb"),
        )
    })
    .collect()
}

fn wal_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push("-wal");
    PathBuf::from(os)
}

fn read_cli_credentials_key(path: &Path) -> Option<String> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            diagnose::log_error(
                &format!("unable to read Devin CLI credentials at {}", path.display()),
                error,
            );
            return None;
        }
    };
    toml_string_value(&content, CLI_CREDENTIALS_KEY)
}

/// Parses a top-level string key from Devin CLI's flat `credentials.toml`.
fn toml_string_value(content: &str, name: &str) -> Option<String> {
    let mut in_root = true;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_root = false;
            continue;
        }
        if !in_root {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != name {
            continue;
        }
        let parsed = parse_toml_string(value.trim())?;
        let trimmed = parsed.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn parse_toml_string(value: &str) -> Option<String> {
    if let Some(rest) = value.strip_prefix('\'') {
        let (inner, _) = rest.split_once('\'')?;
        return Some(inner.to_string());
    }
    if let Some(rest) = value.strip_prefix('"') {
        let mut out = String::with_capacity(rest.len());
        let mut chars = rest.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                },
                other => out.push(other),
            }
        }
        return None;
    }
    let bare = value.split('#').next().unwrap_or(value).trim();
    (!bare.is_empty()).then(|| bare.to_string())
}

fn read_state_db_key(label: &str, path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let raw = match crate::winsqlite::query_optional_text(
        path,
        "SELECT value FROM ItemTable WHERE key = ?1",
        STATE_DB_AUTH_KEY,
    ) {
        Ok(Some(value)) if !value.is_empty() => value,
        Ok(_) => return None,
        Err(error) => {
            diagnose::log(format!("unable to read {label} state database: {error}"));
            return None;
        }
    };
    let status: WindsurfAuthStatus = match serde_json::from_str(&raw) {
        Ok(status) => status,
        Err(error) => {
            diagnose::log_error(&format!("unable to parse {label} auth status"), error);
            return None;
        }
    };
    status
        .api_key
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
}

fn fetch_devin_usage(key: &str) -> Result<UsageData, PollError> {
    let body = serde_json::json!({
        "metadata": {
            "apiKey": key,
            "ideName": DEVIN_IDE_NAME,
            "ideVersion": DEVIN_IDE_VERSION,
            "extensionName": DEVIN_IDE_NAME,
            "extensionVersion": DEVIN_IDE_VERSION,
            "locale": "en",
        }
    });
    let mut response = match build_agent()?
        .post(DEVIN_STATUS_URL)
        .header("Connect-Protocol-Version", "1")
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .send_json(&body)
        .and_then(super::check_http_status)
    {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(401)) => return Err(PollError::AuthRequired),
        Err(ureq::Error::StatusCode(code)) => {
            diagnose::log(format!("Devin status endpoint returned status {code}"));
            return Err(PollError::HttpStatus(code));
        }
        Err(error) => {
            diagnose::log_error("Devin usage request failed", error);
            return Err(PollError::NetworkError);
        }
    };

    let response: UserStatusResponse = response.body_mut().read_json().map_err(|error| {
        diagnose::log_error("unable to parse Devin usage response", error);
        PollError::UnexpectedResponse
    })?;
    devin_usage_from_status(response).ok_or_else(|| {
        diagnose::log("Devin status response did not include quota usage");
        PollError::UnexpectedResponse
    })
}

/// Parses a saved response body as a poll would, for the provider contract test
/// in `poller::tests`.
#[cfg(test)]
pub(super) fn usage_from_fixture(body: &str) -> Option<UsageData> {
    devin_usage_from_status(serde_json::from_str(body).ok()?)
}

fn devin_usage_from_status(response: UserStatusResponse) -> Option<UsageData> {
    let plan = response.user_status?.plan_status?;
    let hide_daily = response
        .plan_info
        .as_ref()
        .is_some_and(|info| info.hide_daily_quota)
        || plan
            .plan_info
            .as_ref()
            .is_some_and(|info| info.hide_daily_quota);
    let hide_weekly = response
        .plan_info
        .as_ref()
        .is_some_and(|info| info.hide_weekly_quota)
        || plan
            .plan_info
            .as_ref()
            .is_some_and(|info| info.hide_weekly_quota);

    let (session, session_label) = if hide_daily {
        (UsageSection::default(), None)
    } else {
        match quota_section(
            plan.daily_quota_remaining_percent,
            plan.daily_quota_reset_at_unix,
        ) {
            Some(section) => (section, Some("1d".into())),
            None => (UsageSection::default(), None),
        }
    };

    let weekly = if hide_weekly {
        UsageSection::default()
    } else {
        quota_section(
            plan.weekly_quota_remaining_percent,
            plan.weekly_quota_reset_at_unix,
        )
        .unwrap_or_default()
    };

    if !session.available && !weekly.available {
        return None;
    }

    Some(UsageData {
        session,
        session_label,
        weekly,
        weekly_label: None,
        monthly: None,
        credits: None,
        stale: false,
        ..Default::default()
    })
}

fn quota_section(
    remaining_percent: Option<f64>,
    reset_at_unix: Option<u64>,
) -> Option<UsageSection> {
    let resets_at =
        reset_at_unix.and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)));
    // Proto3 omits zero-valued numeric fields, so a reset timestamp without a
    // remaining percentage means the quota window is exhausted (0% left).
    let remaining = remaining_percent
        .filter(|value| value.is_finite())
        .or_else(|| resets_at.map(|_| 0.0))?
        .clamp(0.0, 100.0);
    Some(UsageSection {
        available: true,
        percentage: (100.0 - remaining).clamp(0.0, 100.0),
        resets_at,
    })
}

fn deserialize_optional_f64<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Number(f64),
        Text(String),
    }

    let Some(raw) = Option::<Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let parsed = match raw {
        Value::Number(value) => Some(value),
        Value::Text(value) => value.trim().parse::<f64>().ok(),
    };
    Ok(parsed.filter(|value| value.is_finite()))
}

fn deserialize_optional_unix_secs<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Unsigned(u64),
        Signed(i64),
        Text(String),
    }

    let Some(raw) = Option::<Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let seconds = match raw {
        Value::Unsigned(value) => Some(value),
        Value::Signed(value) => u64::try_from(value).ok(),
        Value::Text(value) => value.trim().parse::<u64>().ok(),
    };
    Ok(seconds.filter(|seconds| *seconds > 0))
}

fn is_usable_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|byte| !byte.is_ascii_control())
}

fn non_empty_environment(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn secret_signature(source: &str, value: &str) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{source}|present|{}|{:x}", value.len(), hasher.finish())
}

fn path_signature(kind: &str, path: &Path) -> String {
    let key = format!("{kind}:{}", path.display());
    match std::fs::metadata(path) {
        Ok(metadata) => {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|value| value.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|value| value.as_nanos())
                .unwrap_or(0);
            format!("{key}|present|{}|{modified}", metadata.len())
        }
        Err(_) => format!("{key}|missing"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(json: serde_json::Value) -> Option<UsageData> {
        devin_usage_from_status(serde_json::from_value(json).unwrap())
    }

    #[test]
    fn pro_plan_maps_daily_and_weekly_quotas() {
        let data = usage(serde_json::json!({
            "userStatus": {
                "planStatus": {
                    "planInfo": {
                        "planName": "Pro",
                        "isDevin": true,
                        "billingStrategy": "BILLING_STRATEGY_QUOTA"
                    },
                    "dailyQuotaRemainingPercent": 72,
                    "weeklyQuotaRemainingPercent": 86,
                    "dailyQuotaResetAtUnix": "1796803200",
                    "weeklyQuotaResetAtUnix": "1797148800"
                }
            }
        }))
        .unwrap();

        assert!(data.session.available);
        assert_eq!(data.session.percentage, 28.0);
        assert_eq!(data.session_label.as_deref(), Some("1d"));
        assert_eq!(
            data.session.resets_at,
            Some(UNIX_EPOCH + Duration::from_secs(1_796_803_200))
        );
        assert!(data.weekly.available);
        assert_eq!(data.weekly.percentage, 14.0);
        assert_eq!(
            data.weekly.resets_at,
            Some(UNIX_EPOCH + Duration::from_secs(1_797_148_800))
        );
        assert!(data.monthly.is_none());
        assert!(data.credits.is_none());
    }

    #[test]
    fn max_plan_hides_daily_quota_and_keeps_weekly() {
        let data = usage(serde_json::json!({
            "userStatus": {
                "planStatus": {
                    "planInfo": {
                        "planName": "Max",
                        "hideDailyQuota": true
                    },
                    "dailyQuotaRemainingPercent": 100,
                    "weeklyQuotaRemainingPercent": 65,
                    "weeklyQuotaResetAtUnix": "1797148800"
                }
            }
        }))
        .unwrap();

        assert!(!data.session.available);
        assert!(data.session_label.is_none());
        assert!(data.weekly.available);
        assert_eq!(data.weekly.percentage, 35.0);
    }

    #[test]
    fn proto3_omitted_zero_remaining_with_reset_reports_exhausted() {
        let data = usage(serde_json::json!({
            "userStatus": {
                "planStatus": {
                    "planInfo": { "hideDailyQuota": true },
                    "weeklyQuotaResetAtUnix": "1797148800"
                }
            }
        }))
        .unwrap();

        assert!(!data.session.available);
        assert!(data.weekly.available);
        assert_eq!(data.weekly.percentage, 100.0);
        assert_eq!(
            data.weekly.resets_at,
            Some(UNIX_EPOCH + Duration::from_secs(1_797_148_800))
        );
    }

    #[test]
    fn out_of_range_reset_timestamp_keeps_explicit_quota_only() {
        let section = quota_section(Some(42.0), Some(u64::MAX)).unwrap();
        assert_eq!(section.percentage, 58.0);
        assert!(section.resets_at.is_none());

        assert!(quota_section(None, Some(u64::MAX)).is_none());
    }

    #[test]
    fn responses_without_quota_fields_are_rejected() {
        assert!(usage(serde_json::json!({})).is_none());
        assert!(usage(serde_json::json!({"userStatus": {}})).is_none());
        assert!(usage(serde_json::json!({"userStatus": {"planStatus": {}}})).is_none());
    }

    #[test]
    fn cli_credentials_toml_parses_quoted_and_commented_values() {
        let read = |content: &str| toml_string_value(content, CLI_CREDENTIALS_KEY);
        assert_eq!(
            read("windsurf_api_key = \"devin-session-token$example\"\napi_server_url = \"https://server.codeium.com\"\n").as_deref(),
            Some("devin-session-token$example")
        );
        assert_eq!(
            read("# comment\nwindsurf_api_key = 'sk-ws-example' # trailing\n").as_deref(),
            Some("sk-ws-example")
        );
        assert!(read("[other]\nwindsurf_api_key = \"ignored\"\n").is_none());
        assert!(read("windsurf_api_key = \"\"\n").is_none());
    }

    #[test]
    fn control_characters_in_tokens_are_refused() {
        assert!(is_usable_token("devin-session-token$example"));
        assert!(!is_usable_token(""));
        assert!(!is_usable_token("bad\ntoken"));
    }
}
