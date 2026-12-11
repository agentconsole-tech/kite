//! Agent observability (`companies/agent-observability`;
//! `server/src/services/agent-observability*.ts`): one OpenTelemetry (OTLP)
//! destination per company for its agents' runs. Pure: the settings, their
//! checks, and the environment a run gets. Claude Code exports its own
//! metrics and events when these variables are set; Kite only turns it on
//! and points it. The auth header comes from a company secret, so no
//! credential is ever stored in the settings.

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// How the collector is reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OtlpProtocol {
    #[default]
    HttpProtobuf,
    HttpJson,
    Grpc,
}

impl OtlpProtocol {
    /// The value of `OTEL_EXPORTER_OTLP_PROTOCOL`.
    pub fn as_env(self) -> &'static str {
        match self {
            OtlpProtocol::HttpProtobuf => "http/protobuf",
            OtlpProtocol::HttpJson => "http/json",
            OtlpProtocol::Grpc => "grpc",
        }
    }
}

/// A company's destination. Off until turned on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ObservabilitySettings {
    pub enabled: bool,
    /// Base URL of the collector, e.g. `https://otlp.example.com`.
    pub endpoint: String,
    pub protocol: OtlpProtocol,
    /// Name of a company secret holding the headers, e.g. `Authorization=Bearer …`.
    pub headers_secret: Option<String>,
    /// Also export the text of prompts (off: only that a prompt happened).
    pub include_prompts: bool,
}

/// Check the settings before they're saved (only when turned on).
pub fn check(s: &ObservabilitySettings) -> Result<ObservabilitySettings> {
    let mut s = s.clone();
    s.endpoint = s.endpoint.trim().trim_end_matches('/').to_string();
    s.headers_secret = s
        .headers_secret
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    if s.enabled {
        let ok = (s.endpoint.starts_with("https://") || s.endpoint.starts_with("http://"))
            && s.endpoint.len() > 8
            && !s.endpoint.contains(char::is_whitespace);
        if !ok {
            return Err(OrgError::invalid(
                "The endpoint is a URL like https://otlp.example.com",
            ));
        }
    }
    Ok(s)
}

/// The variables a run gets (plain ones; the headers value is added by the engine from the secret).
pub fn run_env(
    s: &ObservabilitySettings,
    org_id: &str,
    agent_id: &str,
    task: &str,
) -> Vec<(String, String)> {
    if !s.enabled {
        return Vec::new();
    }
    let mut v = vec![
        ("CLAUDE_CODE_ENABLE_TELEMETRY".to_string(), "1".to_string()),
        ("OTEL_METRICS_EXPORTER".into(), "otlp".into()),
        ("OTEL_LOGS_EXPORTER".into(), "otlp".into()),
        (
            "OTEL_EXPORTER_OTLP_PROTOCOL".into(),
            s.protocol.as_env().into(),
        ),
        ("OTEL_EXPORTER_OTLP_ENDPOINT".into(), s.endpoint.clone()),
        (
            "OTEL_RESOURCE_ATTRIBUTES".into(),
            format!("kite.org={org_id},kite.agent={agent_id},kite.task={task}"),
        ),
    ];
    if s.include_prompts {
        v.push(("OTEL_LOG_USER_PROMPTS".into(), "1".into()));
    }
    v
}

/// The test event Kite sends (OTLP/JSON logs) and the path it goes to.
pub fn test_event(org_id: &str, marker: &str) -> (String, serde_json::Value) {
    let body = serde_json::json!({ "resourceLogs": [{
        "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "kite" } }, { "key": "kite.org", "value": { "stringValue": org_id } }] },
        "scopeLogs": [{ "logRecords": [{ "severityText": "INFO", "body": { "stringValue": format!("Kite observability test {marker}") } }] }]
    }] });
    ("/v1/logs".into(), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_checked_only_when_on() {
        assert!(check(&ObservabilitySettings::default()).is_ok());
        assert!(check(&ObservabilitySettings {
            enabled: true,
            endpoint: "otlp.example.com".into(),
            ..Default::default()
        })
        .is_err());
        let s = check(&ObservabilitySettings {
            enabled: true,
            endpoint: " https://otlp.example.com/ ".into(),
            headers_secret: Some(" ".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            (s.endpoint.as_str(), s.headers_secret),
            ("https://otlp.example.com", None)
        );
    }

    #[test]
    fn runs_get_telemetry_variables_only_when_on() {
        assert!(run_env(&ObservabilitySettings::default(), "o", "a", "t").is_empty());
        let s = ObservabilitySettings {
            enabled: true,
            endpoint: "https://x.io".into(),
            include_prompts: true,
            ..Default::default()
        };
        let env = run_env(&s, "o1", "a1", "KIT-1");
        assert!(env.contains(&("CLAUDE_CODE_ENABLE_TELEMETRY".into(), "1".into())));
        assert!(env.contains(&("OTEL_EXPORTER_OTLP_PROTOCOL".into(), "http/protobuf".into())));
        assert!(env
            .iter()
            .any(|(k, v)| k == "OTEL_RESOURCE_ATTRIBUTES" && v.contains("kite.task=KIT-1")));
        assert!(env.iter().any(|(k, _)| k == "OTEL_LOG_USER_PROMPTS"));
        assert!(test_event("o1", "m")
            .1
            .to_string()
            .contains("Kite observability test m"));
    }
}
