use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::windows_credentials::{self, StoredCredential};
use super::{build_agent, parse_iso8601, PollError};
use crate::diagnose;
use crate::models::{UsageData, UsageSection};

/// The budget endpoint Mistral Vibe reads for its own `/status` usage line.
const MISTRAL_BUDGET_URL: &str = "https://api.mistral.ai/v1/billing/budget";
/// Vibe reads this variable before anything it stored itself.
const API_KEY_ENVIRONMENT: &str = "MISTRAL_API_KEY";
const VIBE_HOME_ENV: &str = "VIBE_HOME";
/// Vibe signs in through Python `keyring`, which on Windows writes a generic
/// credential named after the service with the key name as its user name.
/// When that target already holds another key, keyring falls back to
/// `<user>@<service>`.
const KEYRING_SERVICE: &str = "ai.mistral.vibe";
const USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Deserialize)]
struct BudgetResponse {
    #[serde(default)]
    vibe_budget: Option<VibeBudget>,
}

#[derive(Debug, Deserialize)]
struct VibeBudget {
    #[serde(default)]
    usage_percentage: Option<f64>,
    #[serde(default)]
    reset_at: Option<String>,
}

struct KeyCandidate {
    source: String,
    key: String,
}

pub(super) fn poll_mistral() -> Result<UsageData, PollError> {
    let candidates = key_candidates();
    if candidates.is_empty() {
        diagnose::log(
            "Mistral usage poll failed: no Mistral Vibe login found (sign in with 'vibe', or set MISTRAL_API_KEY)",
        );
        return Err(PollError::NoCredentials);
    }

    let mut last_error = PollError::AuthRequired;
    for candidate in &candidates {
        match fetch_mistral_usage(&candidate.key) {
            Ok(usage) => return Ok(usage),
            // Another stored key may belong to a workspace that can see its
            // usage; a 404 means this platform has no Vibe billing.
            Err(error @ (PollError::AuthRequired | PollError::HttpStatus(403 | 404))) => {
                diagnose::log(format!(
                    "Mistral rejected the key from {}: {error:?}",
                    candidate.source
                ));
                last_error = error;
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

/// Fingerprints only: secrets are hashed, files reduced to their size and
/// write time, stored logins to their target names and write times.
pub(super) fn credential_watch_snapshot(_all_sources: bool) -> Vec<String> {
    let environment = match non_empty_environment(API_KEY_ENVIRONMENT) {
        Some(value) => secret_signature(API_KEY_ENVIRONMENT, &value),
        None => format!("{API_KEY_ENVIRONMENT}|missing"),
    };
    let env_file = match vibe_env_path() {
        Some(path) => path_signature("vibe-env", &path),
        None => "vibe-env|unavailable".into(),
    };
    [environment, env_file]
        .into_iter()
        .chain(
            keyring_credentials()
                .into_iter()
                .map(|credential| format!("{}|{}", credential.target, credential.last_written)),
        )
        .collect()
}

/// Vibe's own order: the environment, then its `.env` file, then the keyring.
fn key_candidates() -> Vec<KeyCandidate> {
    let environment = non_empty_environment(API_KEY_ENVIRONMENT).map(|key| KeyCandidate {
        source: format!("environment variable {API_KEY_ENVIRONMENT}"),
        key,
    });
    let env_file = vibe_env_path().and_then(|path| {
        let key = read_env_file_key(&path)?;
        Some(KeyCandidate {
            source: path.display().to_string(),
            key,
        })
    });
    let stored = keyring_credentials()
        .into_iter()
        .map(|credential| KeyCandidate {
            source: format!("Windows credential {}", credential.target),
            key: credential.secret.trim().to_string(),
        });

    let mut candidates: Vec<KeyCandidate> = Vec::new();
    for candidate in environment.into_iter().chain(env_file).chain(stored) {
        if is_header_safe_token(&candidate.key)
            && !candidates
                .iter()
                .any(|existing| existing.key == candidate.key)
        {
            candidates.push(candidate);
        }
    }
    candidates
}

fn vibe_env_path() -> Option<PathBuf> {
    if let Some(home) = non_empty_environment(VIBE_HOME_ENV) {
        return crate::accounts::expand_path(Path::new(&home)).map(|home| home.join(".env"));
    }
    Some(crate::known_folders::home_dir()?.join(".vibe").join(".env"))
}

fn read_env_file_key(path: &Path) -> Option<String> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            diagnose::log_error(
                &format!("unable to read Mistral Vibe settings at {}", path.display()),
                error,
            );
            return None;
        }
    };
    env_file_value(&content, API_KEY_ENVIRONMENT)
}

/// Vibe writes this file with python-dotenv, which quotes values; hand-edited
/// files may also use `export` or no quotes at all.
fn env_file_value(content: &str, name: &str) -> Option<String> {
    content.lines().rev().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let (key, value) = line.split_once('=')?;
        if key.trim() != name {
            return None;
        }
        let value = value.trim();
        let value = ['\'', '"']
            .into_iter()
            .find_map(|quote| {
                value
                    .strip_prefix(quote)
                    .and_then(|rest| rest.split_once(quote))
                    .map(|(inner, _)| inner)
            })
            .unwrap_or_else(|| value.split(" #").next().unwrap_or(value).trim());
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// Only the Mistral key: Vibe keeps other providers' keys under the same
/// service name, told apart by user name.
fn keyring_credentials() -> Vec<StoredCredential> {
    let compound = format!("{API_KEY_ENVIRONMENT}@{KEYRING_SERVICE}");
    windows_credentials::enumerate_generic(KEYRING_SERVICE)
        .into_iter()
        .filter(|credential| {
            credential.target == KEYRING_SERVICE
                && credential.user_name.as_deref() == Some(API_KEY_ENVIRONMENT)
        })
        .chain(
            windows_credentials::enumerate_generic(&compound)
                .into_iter()
                .filter(|credential| credential.target == compound),
        )
        .collect()
}

fn fetch_mistral_usage(key: &str) -> Result<UsageData, PollError> {
    let mut response = match build_agent()?
        .get(MISTRAL_BUDGET_URL)
        .header("Authorization", &format!("Bearer {key}"))
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .call()
        .and_then(super::check_http_status)
    {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(401)) => return Err(PollError::AuthRequired),
        Err(ureq::Error::StatusCode(code)) => {
            // 403: the key's workspace role cannot see inference usage.
            diagnose::log(format!("Mistral budget endpoint returned status {code}"));
            return Err(PollError::HttpStatus(code));
        }
        Err(error) => {
            diagnose::log_error("Mistral usage request failed", error);
            return Err(PollError::NetworkError);
        }
    };

    let response: BudgetResponse = response.body_mut().read_json().map_err(|error| {
        diagnose::log_error("unable to parse Mistral usage response", error);
        PollError::UnexpectedResponse
    })?;
    mistral_usage_from_budget(response).ok_or_else(|| {
        diagnose::log("Mistral usage response has no Vibe budget");
        PollError::UnexpectedResponse
    })
}

/// Parses a saved response body as a poll would, for the provider contract test
/// in `poller::tests`.
#[cfg(test)]
pub(super) fn usage_from_fixture(body: &str) -> Option<UsageData> {
    mistral_usage_from_budget(serde_json::from_str(body).ok()?)
}

fn mistral_usage_from_budget(response: BudgetResponse) -> Option<UsageData> {
    let budget = response.vibe_budget?;
    let percentage = budget
        .usage_percentage
        .filter(|value| value.is_finite())?
        .clamp(0.0, 100.0);

    // The Vibe allowance is one monthly pool with no short window, so like
    // Copilot it lands in `weekly`, which is what tray badges read.
    let window = UsageSection {
        available: true,
        percentage,
        resets_at: parse_iso8601(budget.reset_at.as_deref()),
    };
    Some(UsageData {
        session: UsageSection::default(),
        weekly: window.clone(),
        weekly_label: Some("30d".into()),
        monthly: Some(window),
        credits: None,
        stale: false,
        ..Default::default()
    })
}

/// Keys go into a header, so anything that could split it is unusable.
fn is_header_safe_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic())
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
                .and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok())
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
    use std::time::{Duration, UNIX_EPOCH};

    fn usage(json: serde_json::Value) -> Option<UsageData> {
        mistral_usage_from_budget(serde_json::from_value(json).unwrap())
    }

    #[test]
    fn the_vibe_budget_maps_to_the_monthly_pool() {
        let data = usage(serde_json::json!({
            "vibe_budget": {
                "usage_percentage": 37.5,
                "initial_budget": 15.0,
                "reset_at": "2026-12-01T00:00:00Z",
                "payg_enabled": false
            }
        }))
        .unwrap();

        assert!(data.weekly.available);
        assert_eq!(data.weekly.percentage, 37.5);
        assert_eq!(data.weekly_label.as_deref(), Some("30d"));
        assert_eq!(data.monthly.as_ref(), Some(&data.weekly));
        assert_eq!(
            data.weekly.resets_at,
            Some(UNIX_EPOCH + Duration::from_secs(1_796_083_200))
        );
        assert!(!data.session.available);
        assert!(data.credits.is_none());
        assert!(data.limits.is_empty());
    }

    #[test]
    fn overspent_budgets_clamp_and_a_missing_reset_is_allowed() {
        let data = usage(serde_json::json!({
            "vibe_budget": {"usage_percentage": 112.0, "reset_at": null, "payg_enabled": true}
        }))
        .unwrap();
        assert_eq!(data.weekly.percentage, 100.0);
        assert!(data.weekly.resets_at.is_none());
    }

    #[test]
    fn responses_without_a_vibe_budget_are_rejected() {
        assert!(usage(serde_json::json!({})).is_none());
        assert!(usage(serde_json::json!({"vibe_budget": null})).is_none());
        assert!(usage(serde_json::json!({"vibe_budget": {"initial_budget": 15.0}})).is_none());
    }

    #[test]
    fn env_file_keys_parse_as_vibe_writes_them() {
        let read = |content: &str| env_file_value(content, API_KEY_ENVIRONMENT);
        assert_eq!(
            read("MISTRAL_API_KEY='abc123'\n").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            read("MISTRAL_API_KEY=\"abc123\"").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            read("export MISTRAL_API_KEY=abc123").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            read("  MISTRAL_API_KEY = abc123 # note\r\n").as_deref(),
            Some("abc123")
        );
        // The last assignment wins, as it does when dotenv loads the file.
        assert_eq!(
            read("MISTRAL_API_KEY='old'\nOTHER=1\nMISTRAL_API_KEY='new'").as_deref(),
            Some("new")
        );
        assert!(read("OTHER_MISTRAL_API_KEY='abc'\n# MISTRAL_API_KEY=x").is_none());
        assert!(read("MISTRAL_API_KEY=''").is_none());
        assert!(read("").is_none());
    }

    #[test]
    fn keys_that_could_split_a_header_are_refused() {
        assert!(is_header_safe_token("abc123"));
        assert!(!is_header_safe_token(""));
        assert!(!is_header_safe_token("abc\r\nInjected: yes"));
        assert!(!is_header_safe_token("two words"));
    }
}
