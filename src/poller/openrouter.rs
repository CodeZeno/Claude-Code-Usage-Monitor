use serde::Deserialize;

use super::{build_agent, check_http_status, parse_iso8601, PollError};
use crate::models::{OpenRouterSpend, UsageData, UsageSection};

#[derive(Deserialize)]
struct Response {
    data: KeyUsage,
}

#[derive(Deserialize)]
struct KeyUsage {
    usage_daily: Option<f64>,
    usage_weekly: Option<f64>,
    usage_monthly: Option<f64>,
    effective_budget: Option<Budget>,
    budgets: Option<Vec<Budget>>,
    limit: Option<f64>,
    limit_remaining: Option<f64>,
    limit_reset: Option<String>,
}

#[derive(Deserialize)]
struct Budget {
    scope: Option<String>,
    reset_interval: Option<String>,
    resets_at: Option<String>,
    limit_usd: Option<f64>,
    remaining_usd: Option<f64>,
    spend_usd: Option<f64>,
}

pub(super) fn poll_openrouter() -> Result<UsageData, PollError> {
    let key = std::env::var("OPENROUTER_API_KEY").map_err(|_| PollError::NoCredentials)?;
    let key = key.trim();
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(PollError::NoCredentials);
    }
    let mut response = build_agent()?
        .get("https://openrouter.ai/api/v1/key")
        .header("Authorization", &format!("Bearer {key}"))
        .header("Accept", "application/json")
        .call()
        .and_then(check_http_status)
        .map_err(|error| match error {
            ureq::Error::StatusCode(401) => PollError::AuthRequired,
            ureq::Error::StatusCode(code) => PollError::HttpStatus(code),
            _ => PollError::NetworkError,
        })?;
    // Neither a rejected header nor a JSON error containing key metadata is safe to log.
    let response: Response = response
        .body_mut()
        .read_json()
        .map_err(|_| PollError::UnexpectedResponse)?;
    parse(response.data).ok_or(PollError::UnexpectedResponse)
}

fn amount(value: Option<f64>) -> Option<f64> {
    value.filter(|n| n.is_finite() && *n >= 0.0)
}

impl Budget {
    fn apply(&self, spend: &mut OpenRouterSpend) -> Option<(UsageSection, String)> {
        let limit = amount(self.limit_usd).filter(|n| *n > 0.0)?;
        let remaining = self
            .remaining_usd
            .filter(|n| n.is_finite() && *n <= limit)
            .or_else(|| amount(self.spend_usd).map(|used| limit - used))?
            .max(0.0);
        let scope = match self.scope.as_deref() {
            Some("key" | "api_key") => "Key",
            Some("member") => "Member",
            Some("workspace") => "Workspace",
            Some("organization") => "Org",
            _ => "USD",
        };
        let period = match self.reset_interval.as_deref() {
            Some("daily") => " 1d",
            Some("weekly") => " 7d",
            Some("monthly") => " 1mo",
            _ => "",
        };
        spend.budget = Some(limit);
        spend.remaining = Some(remaining);
        Some((
            UsageSection {
                available: true,
                percentage: ((limit - remaining) / limit * 100.0).clamp(0.0, 100.0),
                resets_at: parse_iso8601(self.resets_at.as_deref()),
            },
            format!("{scope}{period}"),
        ))
    }
}

fn parse(data: KeyUsage) -> Option<UsageData> {
    let mut spend = OpenRouterSpend {
        daily: amount(data.usage_daily),
        weekly: amount(data.usage_weekly),
        monthly: amount(data.usage_monthly),
        ..Default::default()
    };
    // Keep each cap paired with its own balance and reset. A member budget
    // can include spend from other keys, even in the same billing window.
    let budget = data
        .effective_budget
        .or_else(|| {
            data.budgets?
                .into_iter()
                .find(|b| matches!(b.scope.as_deref(), Some("key" | "api_key")))
        })
        .unwrap_or(Budget {
            scope: Some("key".into()),
            reset_interval: data.limit_reset,
            resets_at: None,
            limit_usd: data.limit,
            remaining_usd: data.limit_remaining,
            spend_usd: None,
        });
    let mut usage = UsageData::default();
    if let Some((section, label)) = budget.apply(&mut spend) {
        usage.weekly = section;
        usage.weekly_label = Some(label);
    } else if spend == OpenRouterSpend::default() {
        return None;
    }
    usage.openrouter = Some(Box::new(spend));
    Some(usage)
}

#[cfg(test)]
pub(super) fn usage_from_fixture(body: &str) -> Option<UsageData> {
    parse(serde_json::from_str::<Response>(body).ok()?.data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_separate_from_today_and_preserves_reported_reset() {
        let usage = usage_from_fixture(include_str!("fixtures/openrouter.json")).unwrap();
        assert_eq!(usage.weekly.percentage, 40.0);
        assert_eq!(
            usage.weekly.resets_at,
            parse_iso8601(Some("2027-02-01T00:00:00Z"))
        );
        assert_eq!(usage.openrouter.as_ref().unwrap().daily, Some(1.25));
        assert!(!serde_json::to_string(&usage).unwrap().contains("redacted"));
    }

    #[test]
    fn uncapped_spend_has_no_percentage_or_fake_reset() {
        let usage = usage_from_fixture(r#"{"data":{"usage_daily":0,"limit":null}}"#).unwrap();
        assert!(!usage.weekly.available);
        assert_eq!(usage.openrouter.unwrap().daily, Some(0.0));
        for invalid in [
            r#"{"data":{}}"#,
            r#"{"data":{"limit":0,"usage_daily":-1}}"#,
            "bad",
        ] {
            assert!(usage_from_fixture(invalid).is_none());
        }
    }

    #[test]
    fn member_budget_wins_without_mixing_in_the_key_limit() {
        let usage = usage_from_fixture(r#"{"data":{"limit":100,"limit_remaining":90,
            "effective_budget":{"scope":"member","limit_usd":40,"spend_usd":30,"reset_interval":"weekly"}}}"#).unwrap();
        assert_eq!(usage.weekly_label.as_deref(), Some("Member 7d"));
        assert_eq!(usage.weekly.percentage, 75.0);
        assert_eq!(usage.openrouter.unwrap().remaining, Some(10.0));
    }

    #[test]
    fn key_budget_uses_its_own_reset_among_multiple_scopes() {
        let usage = usage_from_fixture(
            r#"{"data":{"budgets":[
            {"scope":"member","limit_usd":100,"remaining_usd":5},
            {"scope":"key","limit_usd":10,"remaining_usd":8,"resets_at":"2027-01-01T00:00:00Z"}
        ]}}"#,
        )
        .unwrap();
        assert_eq!(usage.weekly.percentage, 20.0);
        assert!(usage.weekly.resets_at.is_some());
    }

    #[test]
    fn key_limit_works_without_budget_objects() {
        let usage = usage_from_fixture(r#"{"data":{"limit":10,"limit_remaining":-1}}"#).unwrap();
        assert_eq!(usage.weekly.percentage, 100.0);
        assert_eq!(usage.weekly.resets_at, None);
    }
}
