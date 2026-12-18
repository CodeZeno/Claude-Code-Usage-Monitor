use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use super::claude_desktop;
use super::{
    build_agent, get_header_f64, get_header_i64, parse_iso8601, unix_to_system_time, HttpResponse,
    PollError,
};
use crate::diagnose;
use crate::models::{CreditsSection, UsageData, UsageSection};

mod cli;
mod limits;

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";
// Keep header probes on the low-cost Haiku tier. This API alias follows 4.5
// snapshots, but still needs updating when the Haiku 4.5 generation retires.
const MODEL_FALLBACK_CHAIN: &[&str] = &["claude-haiku-4-5"];
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Deserialize)]
struct UsageResponse {
    five_hour: Option<UsageBucket>,
    seven_day: Option<UsageBucket>,
    spend: Option<SpendResponse>,
    limits: Option<Vec<serde_json::Value>>,
    #[serde(flatten)]
    extra: std::collections::BTreeMap<String, serde_json::Value>,
}

/// Paid credits that carry the account past its plan limits. Amounts are
/// minor units with their own exponent, so the currency is self-describing.
#[derive(Deserialize)]
struct SpendResponse {
    #[serde(default)]
    enabled: bool,
    used: Option<SpendAmount>,
    limit: Option<SpendAmount>,
}

#[derive(Deserialize)]
struct SpendAmount {
    amount_minor: f64,
    #[serde(default)]
    exponent: u32,
}

impl SpendAmount {
    fn major(&self) -> f64 {
        self.amount_minor / 10f64.powi(self.exponent as i32)
    }
}

#[derive(Deserialize)]
struct UsageBucket {
    utilization: f64,
    resets_at: Option<String>,
}

struct Credentials {
    access_token: String,
    expires_at: Option<i64>,
    source: CredentialSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CredentialSource {
    Windows(PathBuf),
    /// The Claude desktop app's own token cache, used when Claude Code has
    /// only ever run inside the desktop app and no CLI login wrote
    /// `~/.claude/.credentials.json`.
    DesktopApp(PathBuf),
    Wsl {
        distro: String,
    },
}

pub(super) fn poll_claude_code() -> Result<UsageData, PollError> {
    let creds = match read_first_credentials() {
        Some(c) => c,
        None => {
            diagnose::log("poll failed: no Claude credentials found");
            return Err(PollError::NoCredentials);
        }
    };

    let creds = refresh_credentials(creds)?;

    fetch_usage_with_fallback(&creds.access_token)
}

/// Explicit profiles are pinned to one source, including when refresh fails.
///
/// The one exception is a profile sitting on the default CLI path. That path
/// is where the desktop app's Claude Code build would have logged in too, and
/// the desktop app can leave `.credentials.json` present but tokenless once it
/// takes the login over. Treating "no usable token there" as the end of the search
/// hides a perfectly good desktop token, so the default path — and only the
/// default path — falls through to the desktop app. A custom export stays
/// pinned, so a multi-account setup can never borrow another account's token.
pub(super) fn poll_account(path: &Path) -> Result<UsageData, PollError> {
    let credentials =
        match read_credentials_from_source(&CredentialSource::Windows(path.to_path_buf())) {
            Some(credentials) => credentials,
            None => desktop_credentials_for_default_path(path).ok_or(PollError::NoCredentials)?,
        };

    let credentials = refresh_credentials(credentials)?;
    fetch_usage_with_fallback(&credentials.access_token)
}

/// A stale CLI token the CLI could not refresh does not end the search for the
/// default profile: the desktop app keeps its own cache fresh while it runs.
fn fresh_desktop_credentials_for_default_path(stale: &CredentialSource) -> Option<Credentials> {
    let CredentialSource::Windows(path) = stale else {
        return None;
    };
    let credentials = desktop_credentials_for_paths(
        &desktop_fallback_paths(path),
        true,
        read_desktop_app_credentials,
    )?;
    diagnose::log("stale CLI token replaced by the Claude desktop app token cache");
    Some(credentials)
}

/// The desktop app's token, but only for a profile that points at the default
/// CLI credentials path.
fn desktop_credentials_for_default_path(path: &Path) -> Option<Credentials> {
    let credentials = desktop_credentials_for_paths(
        &desktop_fallback_paths(path),
        false,
        read_desktop_app_credentials,
    )?;
    diagnose::log("default profile fell back to the Claude desktop app token cache");
    Some(credentials)
}

fn desktop_credentials_for_paths(
    paths: &[PathBuf],
    fresh_only: bool,
    mut read: impl FnMut(&Path) -> Option<Credentials>,
) -> Option<Credentials> {
    paths
        .iter()
        .filter_map(|path| read(path))
        .find(|credentials| !fresh_only || !is_token_expired(credentials.expires_at))
}

fn desktop_fallback_paths(path: &Path) -> Vec<PathBuf> {
    let Some(default) =
        crate::accounts::default_credential_path(crate::providers::ProviderId::Claude)
    else {
        return Vec::new();
    };
    let explicit = std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|value| !value.is_empty());
    desktop_fallback_allowed(path, &default, explicit)
        .then(claude_desktop::config_paths)
        .unwrap_or_default()
}

fn desktop_fallback_allowed(path: &Path, default: &Path, explicit_directory: bool) -> bool {
    // default_credential_path also honors CLAUDE_CONFIG_DIR. That is an
    // explicit account selection, not permission to use the desktop login.
    !explicit_directory && crate::accounts::source_key(path) == crate::accounts::source_key(default)
}

pub(super) fn account_watch_signature(path: &Path) -> String {
    account_watch_signature_with_desktop(path, &desktop_fallback_paths(path))
}

fn account_watch_signature_with_desktop(path: &Path, desktops: &[PathBuf]) -> String {
    let mut signature = crate::accounts::file_signature(path);
    if desktops.is_empty() {
        return signature;
    }
    // Default-path accounts can use either installation. Include even missing
    // caches so a new Store login resumes polling; custom accounts stay pinned.
    for desktop in desktops {
        signature.push('|');
        signature.push_str(&claude_desktop::watch_signature(desktop));
    }
    crate::accounts::fingerprint(&signature)
}

pub(super) fn fetch_usage_with_fallback(token: &str) -> Result<UsageData, PollError> {
    // Try the dedicated usage endpoint first
    if let Some(data) = try_usage_endpoint(token)? {
        // If reset timers are missing, fill them in from the Messages API
        if (data.session.available && data.session.resets_at.is_none())
            || (data.weekly.available && data.weekly.resets_at.is_none())
        {
            if let Ok(fallback) = fetch_usage_via_messages(token) {
                let mut merged = data;
                fill_missing_reset_times(&mut merged, &fallback);
                return Ok(merged);
            }
        }
        return Ok(data);
    }

    // Fall back to Messages API with rate limit headers
    let result = fetch_usage_via_messages(token);
    if result.is_err() {
        diagnose::log("usage endpoint and Messages API fallback both failed");
    }
    result
}

fn fill_missing_reset_times(data: &mut UsageData, fallback: &UsageData) {
    // The usage endpoint is authoritative about which quotas exist. Header
    // probes only supply timers for windows it actually reported.
    for (section, fallback) in [
        (&mut data.session, &fallback.session),
        (&mut data.weekly, &fallback.weekly),
    ] {
        if section.available && section.resets_at.is_none() {
            section.resets_at = fallback.resets_at;
        }
    }
}

pub(super) fn try_usage_endpoint(token: &str) -> Result<Option<UsageData>, PollError> {
    let agent = build_agent()?;

    let mut resp = match agent
        .get(USAGE_URL)
        .header("Authorization", &format!("Bearer {token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .call()
        .and_then(super::check_http_status)
    {
        Ok(resp) => resp,
        Err(error) => match classify_usage_failure(&error) {
            UsageEndpointFailure::Auth => {
                diagnose::log(format!(
                    "usage endpoint returned an auth error ({error}); re-login required"
                ));
                return Err(usage_request_error(&error));
            }
            UsageEndpointFailure::Transient => {
                diagnose::log(format!("usage endpoint temporarily unavailable ({error})"));
                return Err(usage_request_error(&error));
            }
            UsageEndpointFailure::Unsupported => {
                diagnose::log(format!(
                    "usage endpoint unavailable for this account ({error}); trying the Messages API"
                ));
                return Ok(None);
            }
        },
    };

    parse_usage_body(resp.body_mut()).map(Some)
}

fn parse_usage_body(body: &mut ureq::Body) -> Result<UsageData, PollError> {
    let response: UsageResponse = match body.read_json() {
        Ok(response) => response,
        Err(error) => {
            diagnose::log_error("unexpected Claude usage response", error);
            return Err(PollError::UnexpectedResponse);
        }
    };
    validated_usage_from_response(response)
}

/// Parses a saved response body as a poll would, for the provider contract test
/// in `poller::tests`.
#[cfg(test)]
pub(super) fn usage_from_fixture(body: &str) -> Option<UsageData> {
    validated_usage_from_response(serde_json::from_str(body).ok()?).ok()
}

fn validated_usage_from_response(response: UsageResponse) -> Result<UsageData, PollError> {
    let data = usage_from_response(response);
    if !data.sections().any(|section| section.available) {
        diagnose::log("unexpected Claude usage response: no usable usage limits");
        return Err(PollError::UnexpectedResponse);
    }
    Ok(data)
}

fn usage_from_response(response: UsageResponse) -> UsageData {
    let mut data = UsageData {
        limits: limits::parse(
            response.limits.as_deref().unwrap_or_default(),
            &response.extra,
        ),
        ..Default::default()
    };

    if let Some(bucket) = &response.five_hour {
        data.session.available = true;
        data.session.percentage = bucket.utilization;
        data.session.resets_at = parse_iso8601(bucket.resets_at.as_deref());
    }

    if let Some(bucket) = &response.seven_day {
        data.weekly.available = true;
        data.weekly.percentage = bucket.utilization;
        data.weekly.resets_at = parse_iso8601(bucket.resets_at.as_deref());
    }

    // New-format responses may omit the legacy fields. Scoped quotas never
    // replace the all-model session or weekly values used by built-in themes.
    for limit in &data.limits {
        if limit.scope.is_none() {
            match limit.kind.as_str() {
                "session" if !data.session.available => data.session = limit.usage.clone(),
                "weekly_all" if !data.weekly.available => data.weekly = limit.usage.clone(),
                _ => {}
            }
        }
    }

    // Enterprise seats report no five-hour or weekly window: the spend cap is
    // their only limit. Show it as the long window, as Codex does with its
    // spend control, instead of rejecting the response as empty.
    if !data.session.available && !data.weekly.available {
        if let Some(monthly) = response.spend.as_ref().and_then(spend_cap_section) {
            data.weekly = monthly.clone();
            data.weekly_label = Some("30d".to_string());
            data.monthly = Some(monthly);
            // The cap is the limit itself here, not overflow past plan limits.
            return data;
        }
    }

    data.credits = response
        .spend
        .as_ref()
        .and_then(|spend| claude_credits(spend, &data));

    data
}

/// The spend cap as a usage window, for accounts whose only limit it is.
fn spend_cap_section(spend: &SpendResponse) -> Option<UsageSection> {
    let used = spend.used.as_ref()?.major();
    let total = spend.limit.as_ref()?.major();
    if !spend.enabled || !used.is_finite() || !total.is_finite() || total <= 0.0 {
        return None;
    }
    Some(UsageSection {
        available: true,
        percentage: ((used / total) * 100.0).clamp(0.0, 100.0),
        resets_at: None,
    })
}

/// What a failed call to the usage endpoint actually tells us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UsageEndpointFailure {
    /// The credentials were rejected.
    Auth,
    /// Rate limited, a server-side fault, or the network. Retrying later is
    /// the right move. Asking the Messages API instead would spend real quota
    /// on a request whose only purpose is to read headers, and during a rate
    /// limit it would add to the load that caused it.
    Transient,
    /// The endpoint is not usable on this account, which is what the Messages
    /// API fallback exists for.
    Unsupported,
}

fn classify_usage_failure(error: &ureq::Error) -> UsageEndpointFailure {
    match error {
        ureq::Error::StatusCode(401 | 403) => UsageEndpointFailure::Auth,
        ureq::Error::StatusCode(429) => UsageEndpointFailure::Transient,
        ureq::Error::StatusCode(code) if *code >= 500 => UsageEndpointFailure::Transient,
        ureq::Error::StatusCode(_) => UsageEndpointFailure::Unsupported,
        _ => UsageEndpointFailure::Transient,
    }
}

fn usage_request_error(error: &ureq::Error) -> PollError {
    match error {
        ureq::Error::StatusCode(status) => PollError::HttpStatus(*status),
        _ => PollError::NetworkError,
    }
}

/// Unlike Codex, the plan states its own ceiling, so the gauge needs no
/// history: `used` is already the spend against the current cap, and a
/// non-zero figure is the same "credits are in play" observation that the
/// Codex balance gives by falling. Accounts with extra usage switched off
/// report it disabled and get no gauge rather than an empty one.
fn claude_credits(spend: &SpendResponse, data: &UsageData) -> Option<CreditsSection> {
    let used = spend.used.as_ref()?.major();
    let total = spend.limit.as_ref()?.major();
    if !spend.enabled || !total.is_finite() || total <= 0.0 {
        return None;
    }

    // Hold the ordinary windows until one of them is spent and credits have
    // started covering the overflow.
    let limit_reached = data.session.percentage >= 100.0 || data.weekly.percentage >= 100.0;
    if !limit_reached || used <= 0.0 {
        return None;
    }

    Some(CreditsSection {
        percentage: ((used / total) * 100.0).clamp(0.0, 100.0),
        remaining: (total - used).max(0.0),
        total,
    })
}

pub(super) fn fetch_usage_via_messages(token: &str) -> Result<UsageData, PollError> {
    fetch_usage_via_messages_at(token, MESSAGES_URL)
}

fn fetch_usage_via_messages_at(token: &str, url: &str) -> Result<UsageData, PollError> {
    let agent = build_agent()?;
    let mut last_error = PollError::RequestFailed;

    for model in MODEL_FALLBACK_CHAIN {
        let body = serde_json::json!({
            "model": model,
            "max_tokens": 1,
            "messages": [{"role": "user", "content": "."}]
        });

        let response = match agent
            .post(url)
            // A 429 still carries the usage and reset headers this probe needs.
            // Keep polling them without recording or obeying a cooldown.
            .extension(super::retry_after::BypassCooldown)
            .header("Authorization", &format!("Bearer {token}"))
            .header("anthropic-version", "2023-06-01")
            .header("anthropic-beta", "oauth-2025-04-20")
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(&body)
        {
            Ok(resp) => resp,
            Err(error) => {
                last_error = usage_request_error(&error);
                continue;
            }
        };

        let status = response.status().as_u16();
        if status == 401 || status == 403 {
            diagnose::log(format!(
                "messages endpoint returned auth error status {status}; re-login required"
            ));
            return Err(PollError::HttpStatus(status));
        }

        let h5 = response
            .headers()
            .get("anthropic-ratelimit-unified-5h-utilization");
        let h7 = response
            .headers()
            .get("anthropic-ratelimit-unified-7d-utilization");
        let hs = response.headers().get("anthropic-ratelimit-unified-status");

        if h5.is_some() || h7.is_some() || hs.is_some() {
            return Ok(parse_rate_limit_headers(&response));
        }
        last_error = if response.status().is_client_error() || response.status().is_server_error() {
            PollError::HttpStatus(status)
        } else {
            PollError::RequestFailed
        };
    }

    Err(last_error)
}

pub(super) fn parse_rate_limit_headers(response: &HttpResponse) -> UsageData {
    let mut data = UsageData::default();

    data.session.percentage =
        get_header_f64(response, "anthropic-ratelimit-unified-5h-utilization") * 100.0;
    data.session.resets_at = unix_to_system_time(get_header_i64(
        response,
        "anthropic-ratelimit-unified-5h-reset",
    ));

    data.weekly.percentage =
        get_header_f64(response, "anthropic-ratelimit-unified-7d-utilization") * 100.0;
    data.weekly.resets_at = unix_to_system_time(get_header_i64(
        response,
        "anthropic-ratelimit-unified-7d-reset",
    ));
    data.session.available = data.session.resets_at.is_some()
        || response
            .headers()
            .contains_key("anthropic-ratelimit-unified-5h-utilization");
    data.weekly.available = data.weekly.resets_at.is_some()
        || response
            .headers()
            .contains_key("anthropic-ratelimit-unified-7d-utilization");

    let overall_reset = get_header_i64(response, "anthropic-ratelimit-unified-reset");
    let claim = response
        .headers()
        .get("anthropic-ratelimit-unified-representative-claim")
        .and_then(|value| value.to_str().ok());
    data.session.available |= claim == Some("five_hour");
    data.weekly.available |= claim == Some("seven_day");

    if data.session.percentage == 0.0 && data.weekly.percentage == 0.0 {
        let status = response
            .headers()
            .get("anthropic-ratelimit-unified-status")
            .and_then(|value| value.to_str().ok());
        if status == Some("rejected") {
            match claim {
                Some("five_hour") => data.session.percentage = 100.0,
                Some("seven_day") => data.weekly.percentage = 100.0,
                _ => {}
            }
        }

        if data.session.resets_at.is_none() && overall_reset.is_some() {
            data.session.resets_at = unix_to_system_time(overall_reset);
            // Retain the legacy reset binding, but a shared reset alone does
            // not establish that the five-hour window exists.
        }
    }

    data
}

pub(super) fn credential_watch_snapshot(all_sources: bool) -> Vec<String> {
    let sources = if all_sources {
        all_known_credential_sources()
    } else {
        read_first_credentials()
            .map(|credentials| vec![credentials.source])
            .unwrap_or_else(all_known_credential_sources)
    };

    let mut snapshot: Vec<String> = sources
        .into_iter()
        .filter_map(|source| credential_watch_signature(&source))
        .collect();
    snapshot.sort();
    snapshot.dedup();
    snapshot
}

fn refresh_credentials(credentials: Credentials) -> Result<Credentials, PollError> {
    refresh_credentials_with(
        credentials,
        cli_refresh_token,
        read_credentials_from_source,
        fresh_desktop_credentials_for_default_path,
    )
}

fn refresh_credentials_with(
    credentials: Credentials,
    refresh: impl FnOnce(&CredentialSource),
    read: impl FnOnce(&CredentialSource) -> Option<Credentials>,
    fallback: impl FnOnce(&CredentialSource) -> Option<Credentials>,
) -> Result<Credentials, PollError> {
    if !is_token_expired(credentials.expires_at) {
        return Ok(credentials);
    }
    let source = credentials.source;
    refresh(&source);
    // Keep the selected source first. Only the default CLI path may borrow
    // the desktop login; custom exports, desktop caches, and WSL stay pinned.
    read(&source)
        .filter(|credentials| !is_token_expired(credentials.expires_at))
        .or_else(|| fallback(&source))
        .ok_or(PollError::TokenExpired)
}

fn cli_refresh_token(source: &CredentialSource) {
    match source {
        CredentialSource::Windows(path) => {
            // The CLI only owns this filename. A custom export is read-only.
            if path
                .file_name()
                .is_some_and(|name| name == ".credentials.json")
            {
                if let Some(directory) = path.parent() {
                    cli_refresh_windows_token(directory);
                }
            }
        }
        // The desktop app owns this token and refreshes it itself, so there is
        // nothing to drive from here; re-reading the cache is the whole retry.
        CredentialSource::DesktopApp(_) => {
            diagnose::log("Claude desktop app refreshes its own token; re-reading the cache")
        }
        CredentialSource::Wsl { distro } => cli_refresh_wsl_token(distro),
    }
}

fn cli_refresh_windows_token(directory: &Path) {
    let claude_path = resolve_windows_claude_path();
    diagnose::log(format!(
        "checking Windows Claude token refresh support via {claude_path}"
    ));
    cli::refresh(
        cli::windows_command(&claude_path, directory, &["--version"]),
        cli::windows_command(&claude_path, directory, cli::REFRESH_ARGS),
    );
}

fn cli_refresh_wsl_token(distro: &str) {
    diagnose::log(format!(
        "checking WSL Claude token refresh support in distro {distro}"
    ));
    cli::refresh(
        cli::wsl_command(distro, &["--version"]),
        cli::wsl_command(distro, cli::REFRESH_ARGS),
    );
}

fn resolve_windows_claude_path() -> String {
    // Locate the executable first, then capture --version exactly once through
    // the same command builder and account environment used for refresh.
    for name in ["claude.cmd", "claude"] {
        if let Ok(output) = Command::new("where.exe")
            .arg(name)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(path) = stdout
                    .lines()
                    .next()
                    .map(str::trim)
                    .filter(|path| !path.is_empty())
                {
                    return path.to_string();
                }
            }
        }
    }

    if let Some(bundled) = bundled_desktop_claude_path(claude_desktop::data_directories()) {
        return bundled.to_string_lossy().into_owned();
    }

    "claude.cmd".to_string()
}

/// The desktop app ships `claude-code\<version>\claude.exe` under its data
/// directory, including the migrated `%LOCALAPPDATA%\Claude-Data\claude_*`
/// layout. This may be the only binary when the standalone CLI is absent.
fn bundled_desktop_claude_path(data_directories: Vec<PathBuf>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = data_directories
        .into_iter()
        .flat_map(|path| {
            std::fs::read_dir(path.join("claude-code"))
                .into_iter()
                .flatten()
        })
        .flatten()
        .map(|entry| entry.path().join("claude.exe"))
        .filter(|path| path.is_file())
        .collect();
    // Directory order is not version order; the newest install wins.
    candidates.sort_by(|left, right| {
        bundled_claude_version(left)
            .cmp(&bundled_claude_version(right))
            .then_with(|| left.cmp(right))
    });
    candidates.pop()
}

fn bundled_claude_version(path: &Path) -> Option<Vec<u64>> {
    path.parent()?
        .file_name()?
        .to_str()?
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()
}

fn read_first_credentials() -> Option<Credentials> {
    credential_sources_in_order().find_map(|source| read_credentials_from_source(&source))
}

fn read_windows_credentials(path: &Path) -> Option<Credentials> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) => {
            if diagnose::is_enabled() {
                diagnose::log_error(
                    &format!("unable to read Windows credentials at {}", path.display()),
                    error,
                );
            }
            return None;
        }
    };
    parse_credentials(&content, CredentialSource::Windows(path.to_path_buf()))
}

fn read_desktop_app_credentials(path: &Path) -> Option<Credentials> {
    let token = claude_desktop::read_token(path)?;
    diagnose::log("using the Claude desktop app token cache");
    Some(Credentials {
        access_token: token.access_token,
        expires_at: token.expires_at,
        source: CredentialSource::DesktopApp(path.to_path_buf()),
    })
}

fn read_credentials_from_source(source: &CredentialSource) -> Option<Credentials> {
    match source {
        CredentialSource::Windows(path) => read_windows_credentials(path),
        CredentialSource::DesktopApp(path) => read_desktop_app_credentials(path),
        CredentialSource::Wsl { distro } => read_wsl_credentials(distro),
    }
}

fn read_wsl_credentials(distro: &str) -> Option<Credentials> {
    let output = run_with_timeout(
        Command::new("wsl.exe")
            .arg("-d")
            .arg(distro)
            .arg("--")
            .arg("sh")
            .arg("-lc")
            .arg("cat ~/.claude/.credentials.json")
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null()),
        Duration::from_secs(5),
    )?;

    if !output.status.success() {
        diagnose::log(format!(
            "WSL credentials probe failed for distro {distro} with status {}",
            output.status
        ));
        return None;
    }

    let content = String::from_utf8(output.stdout).ok()?;
    parse_credentials(
        &content,
        CredentialSource::Wsl {
            distro: distro.to_string(),
        },
    )
}

fn parse_credentials(content: &str, source: CredentialSource) -> Option<Credentials> {
    let json: serde_json::Value = serde_json::from_str(content).ok()?;
    let oauth = json.get("claudeAiOauth")?;
    Some(Credentials {
        access_token: oauth
            .get("accessToken")?
            .as_str()
            .filter(|token| !token.trim().is_empty())?
            .to_string(),
        expires_at: oauth.get("expiresAt").and_then(|value| value.as_i64()),
        source,
    })
}

/// Credential sources, cheapest first. The WSL probe stays lazy so a machine
/// that resolves a token locally never has to spawn `wsl.exe`.
fn credential_sources_in_order() -> impl Iterator<Item = CredentialSource> {
    let explicit = std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|value| !value.is_empty());
    windows_credential_source()
        .into_iter()
        .chain(
            (!explicit)
                .then(claude_desktop::config_paths)
                .into_iter()
                .flatten()
                .map(CredentialSource::DesktopApp),
        )
        .chain(
            std::iter::once_with(move || {
                if explicit {
                    Vec::new()
                } else {
                    list_wsl_distros()
                }
            })
            .flatten()
            .map(|distro| CredentialSource::Wsl { distro }),
        )
}

fn all_known_credential_sources() -> Vec<CredentialSource> {
    credential_sources_in_order().collect()
}

fn windows_credential_source() -> Option<CredentialSource> {
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|value| !value.is_empty()) {
        return crate::accounts::environment_directory(crate::providers::ProviderId::Claude)
            .map(|directory| CredentialSource::Windows(directory.join(".credentials.json")));
    }
    Some(CredentialSource::Windows(
        crate::known_folders::home_dir()?
            .join(".claude")
            .join(".credentials.json"),
    ))
}

pub(super) fn native_credential_path() -> Option<PathBuf> {
    match windows_credential_source()? {
        CredentialSource::Windows(path) if read_windows_credentials(&path).is_some() => Some(path),
        _ => None,
    }
}

fn credential_watch_signature(source: &CredentialSource) -> Option<String> {
    match source {
        CredentialSource::Windows(path) => Some(windows_credential_watch_signature(path)),
        CredentialSource::DesktopApp(path) => Some(claude_desktop::watch_signature(path)),
        CredentialSource::Wsl { distro } => wsl_credential_watch_signature(distro),
    }
}

fn windows_credential_watch_signature(path: &PathBuf) -> String {
    let key = format!("win:{}", path.display());
    match std::fs::metadata(path) {
        Ok(metadata) => {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
                .map(|value| value.as_nanos())
                .unwrap_or(0);
            format!("{key}|present|{}|{modified}", metadata.len())
        }
        Err(_) => format!("{key}|missing"),
    }
}

fn wsl_credential_watch_signature(distro: &str) -> Option<String> {
    let output = run_with_timeout(
        Command::new("wsl.exe")
            .arg("-d")
            .arg(distro)
            .arg("--")
            .arg("sh")
            .arg("-lc")
            .arg(
                "if [ -f ~/.claude/.credentials.json ]; then stat -c 'present|%s|%Y' ~/.claude/.credentials.json; else echo missing; fi",
            )
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null()),
        Duration::from_secs(5),
    )?;
    let state = if output.status.success() {
        decode_wsl_text(&output.stdout).trim().to_string()
    } else {
        format!("status-{}", output.status)
    };
    Some(format!("wsl:{distro}|{state}"))
}

fn list_wsl_distros() -> Vec<String> {
    let output = match run_with_timeout(
        Command::new("wsl.exe")
            .args(["-l", "-q"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null()),
        Duration::from_secs(5),
    ) {
        Some(output) if output.status.success() => output,
        _ => {
            diagnose::log("unable to enumerate WSL distros");
            return Vec::new();
        }
    };
    decode_wsl_text(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn decode_wsl_text(bytes: &[u8]) -> String {
    decode_utf16le(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
}

fn decode_utf16le(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let body = if bytes.starts_with(&[0xFF, 0xFE]) {
        &bytes[2..]
    } else if looks_like_utf16le(bytes) {
        bytes
    } else {
        return None;
    };
    Some(String::from_utf16_lossy(
        &body
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>(),
    ))
}

fn looks_like_utf16le(bytes: &[u8]) -> bool {
    let sample_len = bytes.len().min(128);
    let units = sample_len / 2;
    units > 0
        && bytes[..sample_len]
            .chunks_exact(2)
            .filter(|chunk| chunk[1] == 0)
            .count()
            * 2
            >= units
}

fn is_token_expired(expires_at: Option<i64>) -> bool {
    expires_at.is_some_and(|expires_at| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        now >= expires_at
    })
}

fn run_with_timeout(command: &mut Command, timeout: Duration) -> Option<std::process::Output> {
    let mut child = command.spawn().ok()?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn repeated_messages_probes_read_usage_and_resets_during_retry_after() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            for poll in 0..2 {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "probe {poll} never connected");
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => panic!("accept failed: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("POST /v1/messages "));
                let mut content_length = 0;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            content_length = value.trim().parse::<usize>().unwrap();
                        }
                    }
                }
                reader.read_exact(&mut vec![0; content_length]).unwrap();
                let response = format!(
                    "HTTP/1.1 429 Too Many Requests\r\n\
                     Retry-After: 7200\r\n\
                     anthropic-ratelimit-unified-5h-utilization: 1\r\n\
                     anthropic-ratelimit-unified-7d-utilization: {}\r\n\
                     anthropic-ratelimit-unified-5h-reset: {}\r\n\
                     anthropic-ratelimit-unified-7d-reset: {}\r\n\
                     Content-Length: 2\r\nConnection: close\r\n\r\n{{}}",
                    if poll == 0 { "0.5" } else { "0.6" },
                    1_800_000_000 + poll,
                    1_800_100_000 + poll,
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let url = format!("http://{address}/v1/messages");
        let readings = [
            fetch_usage_via_messages_at("fixture-token", &url),
            fetch_usage_via_messages_at("fixture-token", &url),
        ];
        server.join().unwrap();
        for (poll, result) in readings.into_iter().enumerate() {
            let data = result.expect("429 headers should remain readable on every poll");
            assert!(data.session.available && data.weekly.available);
            assert_eq!(data.session.percentage, 100.0);
            assert_eq!(data.weekly.percentage, if poll == 0 { 50.0 } else { 60.0 });
            assert_eq!(
                data.session.resets_at,
                unix_to_system_time(Some(1_800_000_000 + poll as i64))
            );
            assert_eq!(
                data.weekly.resets_at,
                unix_to_system_time(Some(1_800_100_000 + poll as i64))
            );
        }
    }
    #[test]
    fn http_failures_keep_their_status_for_account_display() {
        for status in [401, 403, 429, 500, 503] {
            assert_eq!(
                usage_request_error(&ureq::Error::StatusCode(status)),
                PollError::HttpStatus(status)
            );
        }
    }

    /// Ignored by default: proves the default profile resolves usage on a
    /// machine where only the desktop app holds a token. Run it with
    /// `cargo test -- --ignored` while signed in to the desktop app.
    #[test]
    #[ignore = "requires a signed-in Claude desktop app on this machine"]
    fn the_default_profile_resolves_usage_from_the_desktop_app() {
        let path = crate::accounts::default_credential_path(crate::providers::ProviderId::Claude)
            .expect("a default credential path");
        let outcome = poll_account(&path);
        assert!(
            outcome.is_ok(),
            "the default profile should resolve usage from the desktop app, got {outcome:?}"
        );
    }

    #[test]
    fn expired_cli_uses_desktop_only_after_refresh_fails() {
        let source = CredentialSource::Windows(PathBuf::from("fixture/.credentials.json"));
        let desktop = CredentialSource::DesktopApp(PathBuf::from("fixture/config.json"));
        for refreshed_expiry in [None, Some(0), Some(i64::MAX)] {
            let credentials = refresh_credentials_with(
                Credentials {
                    access_token: "expired-cli".into(),
                    expires_at: Some(0),
                    source: source.clone(),
                },
                |selected| assert_eq!(selected, &source),
                |selected| {
                    assert_eq!(selected, &source);
                    refreshed_expiry.map(|expires_at| Credentials {
                        access_token: "refreshed-cli".into(),
                        expires_at: Some(expires_at),
                        source: source.clone(),
                    })
                },
                |selected| {
                    assert_eq!(selected, &source);
                    assert_ne!(refreshed_expiry, Some(i64::MAX));
                    Some(Credentials {
                        access_token: "fresh-desktop".into(),
                        expires_at: Some(i64::MAX),
                        source: desktop.clone(),
                    })
                },
            )
            .unwrap();
            if refreshed_expiry == Some(i64::MAX) {
                assert_eq!(credentials.source, source);
                assert_eq!(credentials.access_token, "refreshed-cli");
            } else {
                assert_eq!(credentials.source, desktop);
                assert_eq!(credentials.access_token, "fresh-desktop");
            }
        }
    }

    #[test]
    fn fresh_cli_does_not_refresh_or_try_another_login() {
        let credentials = refresh_credentials_with(
            Credentials {
                access_token: "fresh-cli".into(),
                expires_at: Some(i64::MAX),
                source: CredentialSource::Windows(PathBuf::from("fixture/.credentials.json")),
            },
            |_| panic!("a fresh token needs no refresh"),
            |_| panic!("a fresh token needs no reread"),
            |_| panic!("a fresh token needs no fallback"),
        )
        .unwrap();
        assert_eq!(credentials.access_token, "fresh-cli");
    }

    #[test]
    fn failed_refresh_without_a_desktop_token_stays_expired() {
        for reread_expiry in [None, Some(0)] {
            let source = CredentialSource::Windows(PathBuf::from("fixture/.credentials.json"));
            let outcome = refresh_credentials_with(
                Credentials {
                    access_token: "expired-cli".into(),
                    expires_at: Some(0),
                    source: source.clone(),
                },
                |_| {},
                |_| {
                    reread_expiry.map(|expires_at| Credentials {
                        access_token: "still-expired".into(),
                        expires_at: Some(expires_at),
                        source,
                    })
                },
                |_| None,
            );
            assert!(matches!(outcome, Err(PollError::TokenExpired)));
        }
    }

    #[test]
    fn desktop_recovery_skips_missing_and_expired_installations() {
        let paths: Vec<_> = ["missing.json", "expired.json", "fresh.json", "unused.json"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let credentials = desktop_credentials_for_paths(&paths, true, |path| {
            if path == paths[0] {
                return None;
            }
            assert_ne!(path, paths[3], "stop once a fresh desktop login is found");
            Some(Credentials {
                access_token: "fixture-desktop".into(),
                expires_at: Some(if path == paths[1] { 0 } else { i64::MAX }),
                source: CredentialSource::DesktopApp(path.to_path_buf()),
            })
        })
        .unwrap();
        assert_eq!(
            credentials.source,
            CredentialSource::DesktopApp(paths[2].clone())
        );
        assert!(
            desktop_credentials_for_paths(&paths, true, |path| Some(Credentials {
                access_token: "expired-desktop".into(),
                expires_at: Some(0),
                source: CredentialSource::DesktopApp(path.to_path_buf()),
            }))
            .is_none()
        );
    }

    #[test]
    fn stale_custom_desktop_and_wsl_sources_stay_pinned() {
        for source in [
            CredentialSource::Windows(PathBuf::from("C:/claude-fallback-test/export.json")),
            CredentialSource::DesktopApp(PathBuf::from("fixture/config.json")),
            CredentialSource::Wsl {
                distro: "fixture-distro".into(),
            },
        ] {
            assert!(fresh_desktop_credentials_for_default_path(&source).is_none());
        }
    }

    #[test]
    fn a_custom_export_never_falls_back_to_the_desktop_app() {
        // The desktop fallback is scoped to the default CLI path. A profile
        // pointing somewhere else must stay pinned even on this machine,
        // where the desktop app does have a usable token.
        let path = std::env::temp_dir().join("claude-custom-export.json");
        assert!(desktop_credentials_for_default_path(&path).is_none());
    }

    #[test]
    fn an_environment_selected_directory_never_uses_the_desktop_login() {
        let native = Path::new("C:/claude-fallback-test/.claude/.credentials.json");
        let custom = Path::new("C:/claude-fallback-test/work/.credentials.json");
        assert!(desktop_fallback_allowed(native, native, false));
        assert!(!desktop_fallback_allowed(custom, native, false));
        // The environment-selected path is also returned as the "default".
        assert!(!desktop_fallback_allowed(custom, custom, true));
        assert!(!desktop_fallback_allowed(native, native, true));
    }

    #[test]
    fn default_profile_watches_desktop_login_and_rotation_without_window_state_noise() {
        let directory = std::env::temp_dir().join(format!(
            "claude-desktop-watch-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let native = directory.join(".credentials.json");
        let desktop = directory.join("config.json");
        // A tokenless CLI file remains unchanged throughout desktop login.
        std::fs::write(&native, r#"{"claudeAiOauth":{"accessToken":""}}"#).unwrap();
        let pinned = account_watch_signature_with_desktop(&native, &[]);
        assert_eq!(pinned, crate::accounts::file_signature(&native));
        let missing = account_watch_signature_with_desktop(&native, std::slice::from_ref(&desktop));
        std::fs::write(
            &desktop,
            r#"{"oauth:tokenCache":"legacy","oauth:tokenCacheV2":"first","window":1}"#,
        )
        .unwrap();
        let logged_in =
            account_watch_signature_with_desktop(&native, std::slice::from_ref(&desktop));
        assert_ne!(missing, logged_in);
        std::fs::write(
            &desktop,
            r#"{"oauth:tokenCache":"legacy","oauth:tokenCacheV2":"first","window":2}"#,
        )
        .unwrap();
        assert_eq!(
            logged_in,
            account_watch_signature_with_desktop(&native, std::slice::from_ref(&desktop))
        );
        std::fs::write(
            &desktop,
            r#"{"oauth:tokenCache":"legacy","oauth:tokenCacheV2":"rotated","window":2}"#,
        )
        .unwrap();
        assert_ne!(
            logged_in,
            account_watch_signature_with_desktop(&native, std::slice::from_ref(&desktop))
        );
        assert_eq!(pinned, account_watch_signature_with_desktop(&native, &[]));
        std::fs::remove_file(&desktop).unwrap();
        assert_eq!(
            missing,
            account_watch_signature_with_desktop(&native, std::slice::from_ref(&desktop))
        );
        std::fs::remove_file(&native).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn default_profile_watches_both_desktop_installations() {
        let root = crate::app_settings::app_data_directory();
        let native = root.join(".credentials.json");
        let desktops = vec![root.join("regular.json"), root.join("store.json")];
        std::fs::write(&desktops[0], r#"{"oauth:tokenCacheV2":"regular"}"#).unwrap();
        let before = account_watch_signature_with_desktop(&native, &desktops);
        let pinned = account_watch_signature_with_desktop(&native, &[]);
        std::fs::write(&desktops[1], r#"{"oauth:tokenCacheV2":"store-login"}"#).unwrap();
        let logged_in = account_watch_signature_with_desktop(&native, &desktops);
        assert_ne!(before, logged_in);
        std::fs::write(&desktops[1], r#"{"oauth:tokenCacheV2":"store-rotated"}"#).unwrap();
        assert_ne!(
            logged_in,
            account_watch_signature_with_desktop(&native, &desktops)
        );
        assert_eq!(pinned, account_watch_signature_with_desktop(&native, &[]));
    }

    #[test]
    fn explicit_missing_or_expired_export_never_uses_another_login() {
        let directory = std::env::temp_dir().join(format!(
            "claude-profile-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("export.json");
        assert_eq!(poll_account(&path), Err(PollError::NoCredentials));
        std::fs::write(
            &path,
            r#"{"claudeAiOauth":{"accessToken":"fixture-token","expiresAt":0}}"#,
        )
        .unwrap();
        assert_eq!(poll_account(&path), Err(PollError::TokenExpired));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn finds_bundled_cli_in_migrated_desktop_data() {
        let temporary = tempfile::tempdir().unwrap();
        let legacy = temporary.path().join("Roaming/Claude");
        let migrated = temporary
            .path()
            .join("Local/Claude-Data/claude_pzs8sxrjxfjjc");
        let older = legacy.join("claude-code/2.1.9/claude.exe");
        let newer = migrated.join("claude-code/2.1.10/claude.exe");
        for path in [&older, &newer] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        std::fs::create_dir_all(migrated.join("claude-code/2.1.11")).unwrap();
        assert_eq!(
            bundled_desktop_claude_path(vec![migrated.clone()]),
            Some(newer.clone())
        );
        assert_eq!(
            bundled_desktop_claude_path(vec![migrated.clone(), legacy]),
            Some(newer.clone())
        );
        std::fs::remove_file(newer).unwrap();
        assert_eq!(bundled_desktop_claude_path(vec![migrated]), None);
    }

    #[test]
    fn bundled_claude_versions_sort_numerically() {
        let older = bundled_claude_version(Path::new("Claude/claude-code/2.1.9/claude.exe"));
        let newer = bundled_claude_version(Path::new("Claude/claude-code/2.1.10/claude.exe"));

        assert!(newer > older);
    }

    #[test]
    fn bundled_claude_versions_reject_non_numeric_directories() {
        let version = bundled_claude_version(Path::new("Claude/claude-code/current/claude.exe"));

        assert_eq!(version, None);
    }

    #[test]
    fn malformed_usage_responses_are_distinct_from_network_and_auth_failures() {
        for json in [
            "not json",
            "{}",
            r#"{"five_hour":{"utilization":"wrong"}}"#,
            r#"{"limits":[{"kind":"weekly_scoped"}]}"#,
        ] {
            let mut body = ureq::Body::builder().data(json.as_bytes().to_vec());
            assert_eq!(
                parse_usage_body(&mut body),
                Err(PollError::UnexpectedResponse)
            );
        }
        assert!(PollError::UnexpectedResponse.is_transient());
        assert!(!PollError::UnexpectedResponse.is_auth());
    }

    #[test]
    fn array_only_usage_fills_standard_windows_without_using_scoped_caps() {
        let mut body = ureq::Body::builder().data(br#"{"limits":[
            {"kind":"session","percent":29},
            {"kind":"weekly_all","percent":26},
            {"kind":"weekly_scoped","percent":99,"is_active":true,"scope":{"model":{"display_name":"Fable"}}}
        ]}"#.to_vec());
        let data = parse_usage_body(&mut body).unwrap();
        assert_eq!(data.session.percentage, 29.0);
        assert_eq!(data.weekly.percentage, 26.0);
        assert_eq!(data.limits.len(), 3);
        assert!(data.session.available && data.weekly.available);
        let data = usage_from_json(
            r#"{"five_hour":{"utilization":10},"seven_day":{"utilization":20},"limits":[{"kind":"session","percent":90},{"kind":"weekly_all","percent":95}]}"#,
        );
        assert_eq!(data.session.percentage, 10.0);
        assert_eq!(data.weekly.percentage, 20.0);
    }

    #[test]
    fn scoped_limits_survive_cache_and_reach_custom_theme_bindings() {
        use crate::providers::ProviderId;
        use crate::theme_engine::{evaluate, format_template, Canvas, DataContext, ThemeRuntime};
        let usage = usage_from_json(
            r#"{"five_hour":{"utilization":29},"seven_day":{"utilization":26},"limits":[{"kind":"weekly_scoped","percent":43,"is_active":true,"scope":{"model":{"id":null,"display_name":"Fable"}}}]}"#,
        );
        let data = crate::models::AppUsageData::from_iter([(ProviderId::Claude, usage)]);
        let json = serde_json::to_string(&data).unwrap();
        let cached: crate::models::AppUsageData = serde_json::from_str(&json).unwrap();
        assert_eq!(data, cached);
        let context = DataContext::from_usage_with_runtime(
            Some(&cached),
            &Canvas::default(),
            ThemeRuntime::default().with_countdown(true),
        );
        for key in [
            "claude.limits.weekly_scoped_fable",
            "claude.model.fable",
            "claude.scoped",
        ] {
            assert_eq!(
                evaluate(&format!("{key}.percentage"), &context).unwrap(),
                43.0
            );
            assert_eq!(evaluate(&format!("{key}.display"), &context).unwrap(), 57.0);
            assert_eq!(
                format_template(&format!("{{{key}.label}} {{{key}:usage_line}}"), &context),
                "Fable 43%"
            );
            assert_eq!(
                format_template(&format!("{{{key}.display:usage_badge}}"), &context),
                "57%"
            );
        }
        assert_eq!(
            evaluate("claude.headline.percentage", &context).unwrap(),
            29.0
        );
        assert_eq!(
            evaluate("claude.weekly.percentage", &context).unwrap(),
            26.0
        );
    }

    fn usage_from_json(json: &str) -> UsageData {
        let response: UsageResponse =
            serde_json::from_str(json).expect("the fixture should deserialize");
        usage_from_response(response)
    }

    #[test]
    fn reported_windows_without_resets_remain_available_at_zero_usage() {
        for percentage in [0.0, 42.0] {
            let data = usage_from_json(&format!(
                r#"{{"five_hour":{{"utilization":{percentage},"resets_at":null}},"seven_day":null}}"#,
            ));
            assert!(data.session.available);
            assert_eq!(data.session.percentage, percentage);
            assert!(data.session.resets_at.is_none());
            assert!(!data.weekly.available);
        }
    }

    #[test]
    fn weekly_and_fable_only_usage_preserves_the_absent_session() {
        for session in ["", "\"five_hour\":null,"] {
            let json = format!(
                r#"{{{session}"seven_day":{{"utilization":26}},"limits":[{{"kind":"weekly_scoped","percent":43,"scope":{{"model":{{"display_name":"Fable"}}}}}}]}}"#
            );
            let mut body = ureq::Body::builder().data(json.into_bytes());
            let data = parse_usage_body(&mut body).unwrap();
            let cached: UsageData =
                serde_json::from_str(&serde_json::to_string(&data).unwrap()).unwrap();
            assert_eq!(cached, data);
            assert!(!data.session.available);
            assert!(data.session.resets_at.is_none());
            assert!(data.weekly.available);
            assert_eq!(data.weekly.percentage, 26.0);
            assert_eq!(data.limits[0].model.as_deref(), Some("Fable"));
            assert_eq!(data.limits[0].usage.percentage, 43.0);
        }
    }

    #[test]
    fn reset_fallback_does_not_restore_absent_windows_or_replace_usage() {
        let fallback = usage_from_json(
            r#"{"five_hour":{"utilization":90,"resets_at":"2030-01-01T00:00:00Z"},"seven_day":{"utilization":95,"resets_at":"2030-01-02T00:00:00Z"}}"#,
        );
        for json in [
            r#"{"seven_day":{"utilization":26}}"#,
            r#"{"five_hour":{"utilization":0}}"#,
            r#"{"five_hour":{"utilization":29,"resets_at":"2030-01-03T00:00:00Z"},"seven_day":{"utilization":26}}"#,
        ] {
            let mut data = usage_from_json(json);
            let original = data.clone();
            fill_missing_reset_times(&mut data, &fallback);
            for (section, original, fallback) in [
                (&data.session, &original.session, &fallback.session),
                (&data.weekly, &original.weekly, &fallback.weekly),
            ] {
                assert_eq!(section.available, original.available);
                assert_eq!(section.percentage, original.percentage);
                assert_eq!(
                    section.resets_at,
                    if original.available {
                        original.resets_at.or(fallback.resets_at)
                    } else {
                        None
                    }
                );
            }
        }
    }

    #[test]
    fn utilization_headers_report_windows_without_reset_headers() {
        for (header, session, weekly) in [
            ("anthropic-ratelimit-unified-5h-utilization", true, false),
            ("anthropic-ratelimit-unified-7d-utilization", false, true),
            ("anthropic-ratelimit-unified-status", false, false),
        ] {
            let response = ureq::http::Response::builder()
                .header(header, "0")
                .body(ureq::Body::builder().data(Vec::new()))
                .unwrap();
            let data = parse_rate_limit_headers(&response);
            assert_eq!(data.session.available, session);
            assert_eq!(data.weekly.available, weekly);
        }
    }

    #[test]
    fn shared_reset_headers_do_not_invent_a_session_window() {
        for status in ["allowed", "rejected"] {
            for (claim, session, weekly) in [
                ("five_hour", true, false),
                ("seven_day", false, true),
                ("unknown", false, false),
            ] {
                let response = ureq::http::Response::builder()
                    .header("anthropic-ratelimit-unified-status", status)
                    .header("anthropic-ratelimit-unified-reset", "1787198224")
                    .header("anthropic-ratelimit-unified-representative-claim", claim)
                    .body(ureq::Body::builder().data(Vec::new()))
                    .unwrap();
                let data = parse_rate_limit_headers(&response);
                assert_eq!(data.session.available, session);
                assert_eq!(data.weekly.available, weekly);
            }
        }
    }

    fn status_error(code: u16) -> ureq::Error {
        ureq::Error::StatusCode(code)
    }

    #[test]
    fn rate_limits_and_server_faults_do_not_trigger_the_messages_fallback() {
        // Spending quota on a Messages request is the wrong answer to being
        // rate limited, and it feeds the condition that caused it.
        assert_eq!(
            classify_usage_failure(&status_error(429)),
            UsageEndpointFailure::Transient
        );
        assert_eq!(
            classify_usage_failure(&status_error(500)),
            UsageEndpointFailure::Transient
        );
        assert_eq!(
            classify_usage_failure(&status_error(503)),
            UsageEndpointFailure::Transient
        );
    }

    #[test]
    fn rejected_credentials_are_kept_separate_from_an_absent_endpoint() {
        assert_eq!(
            classify_usage_failure(&status_error(401)),
            UsageEndpointFailure::Auth
        );
        assert_eq!(
            classify_usage_failure(&status_error(403)),
            UsageEndpointFailure::Auth
        );
        // A 404 is the case the Messages API fallback exists to cover.
        assert_eq!(
            classify_usage_failure(&status_error(404)),
            UsageEndpointFailure::Unsupported
        );
    }

    #[test]
    fn spend_becomes_a_credit_gauge_against_the_plan_cap() {
        // Shape taken from a live /api/oauth/usage response.
        let data = usage_from_json(
            r#"{
                "seven_day": {"utilization": 100.0, "resets_at": null},
                "spend": {
                    "used": {"amount_minor": 1359, "currency": "USD", "exponent": 2},
                    "limit": {"amount_minor": 5000, "currency": "USD", "exponent": 2},
                    "percent": 27,
                    "enabled": true
                }
            }"#,
        );

        let credits = data.credits.expect("enabled spend should expose a gauge");
        assert!((credits.percentage - 27.18).abs() < 0.01, "{credits:?}");
        assert!((credits.remaining - 36.41).abs() < 0.001, "{credits:?}");
        assert_eq!(credits.total, 50.0);
    }

    #[test]
    fn disabled_or_uncapped_spend_gets_no_gauge() {
        assert!(usage_from_json(
            r#"{"seven_day": {"utilization": 100.0},
                "spend": {"used": {"amount_minor": 0, "exponent": 2},
                          "limit": {"amount_minor": 5000, "exponent": 2}, "enabled": false}}"#
        )
        .credits
        .is_none());

        assert!(usage_from_json(
            r#"{"seven_day": {"utilization": 100.0},
                "spend": {"used": {"amount_minor": 10, "exponent": 2},
                          "limit": {"amount_minor": 0, "exponent": 2}, "enabled": true}}"#
        )
        .credits
        .is_none());

        assert!(usage_from_json(r#"{"seven_day": {"utilization": 1.0}}"#)
            .credits
            .is_none());
    }

    #[test]
    fn the_gauge_waits_for_a_spent_window_and_for_credits_to_be_in_play() {
        let spend = r#""spend": {"used": {"amount_minor": 1359, "exponent": 2},
                                 "limit": {"amount_minor": 5000, "exponent": 2}, "enabled": true}"#;

        // Room left in both windows, so the bars stay on the ordinary limits.
        let json = format!(r#"{{"five_hour": {{"utilization": 40.0}}, {spend}}}"#);
        assert!(usage_from_json(&json).credits.is_none());

        // A spent five-hour window is enough; it need not be the weekly one.
        let json = format!(r#"{{"five_hour": {{"utilization": 100.0}}, {spend}}}"#);
        assert!(usage_from_json(&json).credits.is_some());

        // Spent window, but nothing charged to credits yet.
        let json = r#"{"five_hour": {"utilization": 100.0},
                       "spend": {"used": {"amount_minor": 0, "exponent": 2},
                                 "limit": {"amount_minor": 5000, "exponent": 2},
                                 "enabled": true}}"#;
        assert!(usage_from_json(json).credits.is_none());
    }

    #[test]
    fn an_enterprise_spend_cap_is_shown_when_there_are_no_windows() {
        // Shape taken from a live Enterprise /api/oauth/usage response.
        let response: UsageResponse = serde_json::from_str(
            r#"{
                "five_hour": null,
                "seven_day": null,
                "limits": [],
                "spend": {
                    "used": {"amount_minor": 127, "currency": "USD", "exponent": 2},
                    "limit": {"amount_minor": 50000, "currency": "USD", "exponent": 2},
                    "percent": 0,
                    "enabled": true
                }
            }"#,
        )
        .expect("the fixture should deserialize");

        let data = validated_usage_from_response(response)
            .unwrap_or_else(|_| panic!("a spend cap is a usable limit"));

        assert!(!data.session.available);
        assert!(data.weekly.available);
        assert!((data.weekly.percentage - 0.254).abs() < 0.0001, "{data:?}");
        assert_eq!(data.weekly_label.as_deref(), Some("30d"));
        assert_eq!(data.monthly.as_ref(), Some(&data.weekly));
        // The cap is the limit itself, so it is not also shown as credits.
        assert!(data.credits.is_none());
    }

    #[test]
    fn a_disabled_spend_cap_without_windows_is_still_empty() {
        let response: UsageResponse = serde_json::from_str(
            r#"{"five_hour": null, "seven_day": null,
                "spend": {"used": {"amount_minor": 127, "exponent": 2},
                          "limit": {"amount_minor": 50000, "exponent": 2}, "enabled": false}}"#,
        )
        .expect("the fixture should deserialize");

        assert!(validated_usage_from_response(response).is_err());
    }
}
