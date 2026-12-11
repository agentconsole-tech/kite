//! Flows: runnable checks along the Map's edges, pure rules (plan/v2 04-roadmap M4 "Flows layer",
//! 07-feature-inventory 7.2, 7.11 and 8.5; this is Kite's own).
//!
//! A flow is an ordered list of HTTP steps. A step can pull values out of its answer for
//! later steps (`{{var}}`), and its contract says what a good answer looks like.
//!
//! - **Secrets go only through a step's auth,** never into a URL, header or body template, so
//!   they can't end up somewhere that gets shown or logged.
//! - **Runs keep no bodies and no filled-in URLs.** Only step names, status codes, timings
//!   and what failed, worded from the contract rather than the answer.
//! - **A schedule won't write unless told to.** A POST on a timer hits something real each time.
//! - **One failure isn't a problem yet.** A task opens after [`crate::flows::FAILURES_BEFORE_TASK`] in a row,
//!   since a task costs a paid run and a blip costs nothing. A vendor's status never opens one:
//!   nobody here can fix Stripe.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{OrgError, Result};
use crate::guard::Health;

/// Failures in a row before a flow asks its owner to look.
pub const FAILURES_BEFORE_TASK: i64 = 2;
/// Steps in one flow.
pub const MAX_STEPS: usize = 20;
/// How long one step may take.
pub const STEP_TIMEOUT_MS: u64 = 30_000;

str_enum! {
    /// What failing means.
    FlowKind {
        /// Your own system: red on the Map, and a task after repeated failures.
        Check => "check",
        /// Someone else's status page: amber, and nothing to fix here.
        Vendor => "vendor",
    }
}

str_enum! {
    /// How a flow last went.
    FlowStatus { Never => "never", Passed => "passed", Failed => "failed" }
}

str_enum! {
    /// What started a run.
    FlowTrigger { Manual => "manual", Schedule => "schedule" }
}

/// How a step signs in. Values come from company secrets, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FlowAuth {
    #[default]
    None,
    Bearer {
        secret: String,
    },
    Basic {
        username: String,
        secret: String,
    },
    ApiKey {
        header: String,
        secret: String,
    },
}

impl FlowAuth {
    /// The secret this needs, if any.
    pub fn secret_name(&self) -> Option<&str> {
        match self {
            FlowAuth::None => None,
            FlowAuth::Bearer { secret }
            | FlowAuth::Basic { secret, .. }
            | FlowAuth::ApiKey { secret, .. } => Some(secret),
        }
    }
}

/// What a value in the answer must be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum FieldRule {
    Exists,
    String,
    Number,
    Boolean,
    Array,
    Object,
    /// Exactly this JSON value.
    Equals(Value),
}

/// One value checked in the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldCheck {
    /// `data.items[0].id`.
    pub path: String,
    pub rule: FieldRule,
}

/// What a good answer looks like.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contract {
    /// This exact status; `None` means any 2xx.
    pub status: Option<u16>,
    pub max_ms: Option<u64>,
    pub fields: Vec<FieldCheck>,
}

/// A value carried to later steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extract {
    pub var: String,
    pub path: String,
}

/// One request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowStep {
    pub name: String,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub auth: FlowAuth,
    #[serde(default)]
    pub extract: Vec<Extract>,
    #[serde(default)]
    pub expect: Contract,
}

/// How one step went. Holds nothing from the answer beyond its status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepResult {
    pub name: String,
    pub status: Option<u16>,
    pub ms: u64,
    pub failures: Vec<String>,
}

const WRITE_METHODS: &[&str] = &["POST", "PUT", "PATCH", "DELETE"];
const METHODS: &[&str] = &["GET", "HEAD", "OPTIONS", "POST", "PUT", "PATCH", "DELETE"];

fn clean_var(v: &str) -> bool {
    !v.is_empty()
        && !v.starts_with("secret.")
        && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Check a flow before saving it. `scheduled` flows that write need `allow_writes`.
pub fn validate_steps(steps: &[FlowStep], scheduled: bool, allow_writes: bool) -> Result<()> {
    if steps.is_empty() || steps.len() > MAX_STEPS {
        return Err(OrgError::invalid(format!(
            "A flow has between 1 and {MAX_STEPS} steps"
        )));
    }
    let mut known: Vec<&str> = Vec::new();
    for s in steps {
        let name = if s.name.trim().is_empty() {
            "A step"
        } else {
            s.name.as_str()
        };
        if !METHODS.contains(&s.method.as_str()) {
            return Err(OrgError::invalid(format!(
                "{name}: {} isn't a method Kite can send",
                s.method
            )));
        }
        if !(s.url.starts_with("http://")
            || s.url.starts_with("https://")
            || s.url.starts_with("{{"))
        {
            return Err(OrgError::invalid(format!(
                "{name}: the URL needs to start with http:// or https://"
            )));
        }
        if [s.url.as_str(), s.body.as_deref().unwrap_or("")]
            .iter()
            .any(|t| t.contains("{{secret."))
            || s.headers.iter().any(|(_, v)| v.contains("{{secret."))
        {
            return Err(OrgError::invalid(format!(
                "{name}: secrets go in the step's sign-in, not in its text"
            )));
        }
        let mut texts: Vec<&str> = vec![&s.url];
        texts.extend(s.body.as_deref());
        texts.extend(s.headers.iter().map(|(_, v)| v.as_str()));
        for t in texts {
            for v in template_vars(t) {
                if !known.contains(&v) {
                    return Err(OrgError::invalid(format!(
                        "{name} uses {{{{{v}}}}}, but no earlier step sets it"
                    )));
                }
            }
        }
        for e in &s.extract {
            if !clean_var(&e.var) {
                return Err(OrgError::invalid(format!(
                    "{name}: {} isn't a usable variable name",
                    e.var
                )));
            }
            known.push(&e.var);
        }
        if scheduled && !allow_writes && WRITE_METHODS.contains(&s.method.as_str()) {
            return Err(OrgError::invalid(format!(
                "{name} sends a {} on a schedule. Turn on \"may write\" if you mean that.",
                s.method
            )));
        }
    }
    Ok(())
}

/// The `{{var}}` names in a text.
pub fn template_vars(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        let Some(j) = rest[i..].find("}}") else { break };
        out.push(rest[i + 2..i + j].trim());
        rest = &rest[i + j + 2..];
    }
    out
}

/// Fill `{{var}}` in. An unset one is an error, so a half-built request never goes out.
pub fn interpolate(
    text: &str,
    vars: &HashMap<String, String>,
) -> std::result::Result<String, String> {
    let mut out = text.to_string();
    for v in template_vars(text) {
        let value = vars
            .get(v)
            .ok_or_else(|| format!("{{{{{v}}}}} has no value"))?;
        out = out
            .replace(&format!("{{{{{v}}}}}"), value)
            .replace(&format!("{{{{ {v} }}}}"), value);
    }
    Ok(out)
}

/// The value at `a.b[0].c`.
pub fn json_at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut at = v;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        let (key, rest) = part.split_once('[').map_or((part, ""), |(k, r)| (k, r));
        if !key.is_empty() {
            at = at.get(key)?;
        }
        for idx in rest.split('[').filter(|r| !r.is_empty()) {
            at = at.get(idx.trim_end_matches(']').parse::<usize>().ok()?)?;
        }
    }
    Some(at)
}

/// What's wrong with an answer. Worded from the contract and the value's type, never its
/// content, so a stored failure can't hold private data.
pub fn check_contract(c: &Contract, status: u16, body: &str, ms: u64) -> Vec<String> {
    let mut out = Vec::new();
    match c.status {
        Some(want) if want != status => out.push(format!("Expected status {want}, got {status}")),
        None if !(200..300).contains(&status) => {
            out.push(format!("Expected a 2xx status, got {status}"))
        }
        _ => {}
    }
    if let Some(max) = c.max_ms.filter(|m| ms > *m) {
        out.push(format!("Took {ms} ms, more than the {max} ms allowed"));
    }
    if c.fields.is_empty() {
        return out;
    }
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        out.push("The answer isn't JSON, so its fields can't be checked".into());
        return out;
    };
    for f in &c.fields {
        let got = json_at(&json, &f.path);
        let ok = match (&f.rule, got) {
            (_, None) => {
                out.push(format!("{} is missing", f.path));
                continue;
            }
            (FieldRule::Exists, _) => true,
            (FieldRule::String, Some(v)) => v.is_string(),
            (FieldRule::Number, Some(v)) => v.is_number(),
            (FieldRule::Boolean, Some(v)) => v.is_boolean(),
            (FieldRule::Array, Some(v)) => v.is_array(),
            (FieldRule::Object, Some(v)) => v.is_object(),
            (FieldRule::Equals(want), Some(v)) => v == want,
        };
        if !ok {
            out.push(match &f.rule {
                FieldRule::Equals(want) => format!("{} isn't {want}", f.path),
                rule => format!("{} isn't a {}", f.path, format!("{rule:?}").to_lowercase()),
            });
        }
    }
    out
}

/// Pull the step's variables out of its answer. A missing one is a failure, not an empty string.
pub fn extract_vars(
    extract: &[Extract],
    body: &str,
    vars: &mut HashMap<String, String>,
) -> Vec<String> {
    if extract.is_empty() {
        return Vec::new();
    }
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        return vec!["The answer isn't JSON, so later steps can't use it".into()];
    };
    let mut failures = Vec::new();
    for e in extract {
        match json_at(&json, &e.path) {
            Some(Value::String(s)) => {
                vars.insert(e.var.clone(), s.clone());
            }
            Some(v) if !v.is_null() => {
                vars.insert(e.var.clone(), v.to_string());
            }
            _ => failures.push(format!(
                "{} isn't in the answer, so {} has no value",
                e.path, e.var
            )),
        }
    }
    failures
}

/// Should this failure open a task? After enough in a row, on your own system, once.
pub fn should_open_task(
    kind: FlowKind,
    failures_in_a_row: i64,
    has_open_task: bool,
    owner_autonomy: Option<u8>,
) -> bool {
    kind == FlowKind::Check
        && failures_in_a_row >= FAILURES_BEFORE_TASK
        && !has_open_task
        && owner_autonomy.is_some_and(|a| a >= 1)
}

/// A part's ring, given its findings' ring and the flows ending at it. A failing check is red
/// even where Guard hasn't looked; a passing one doesn't make an unchecked part green,
/// since it says nothing about what Guard looks for.
pub fn with_flows(base: Health, flows: impl IntoIterator<Item = (FlowKind, FlowStatus)>) -> Health {
    let mut out = base;
    for (kind, status) in flows {
        if status != FlowStatus::Failed {
            continue;
        }
        match kind {
            FlowKind::Check => out = Health::Red,
            FlowKind::Vendor if out != Health::Red => out = Health::Amber,
            FlowKind::Vendor => {}
        }
    }
    out
}

/// Status pages known to answer in the common `/api/v2/status.json` shape, each one tried.
const VENDOR_STATUS: &[(&str, &str)] = &[
    ("github", "https://www.githubstatus.com"),
    ("openai", "https://status.openai.com"),
    ("vercel", "https://www.vercel-status.com"),
    ("supabase", "https://status.supabase.com"),
    ("cloudflare", "https://www.cloudflarestatus.com"),
    ("linear", "https://linearstatus.com"),
    ("notion", "https://www.notion-status.com"),
];

/// A status check for a vendor, if its page is one Kite knows.
pub fn vendor_status_step(label: &str) -> Option<FlowStep> {
    let name = label.trim().to_lowercase();
    let (_, base) = VENDOR_STATUS.iter().find(|(v, _)| *v == name)?;
    Some(FlowStep {
        name: format!("{} status", label.trim()),
        method: "GET".into(),
        url: format!("{base}/api/v2/status.json"),
        headers: Vec::new(),
        body: None,
        auth: FlowAuth::None,
        extract: Vec::new(),
        expect: Contract {
            status: Some(200),
            max_ms: None,
            fields: vec![FieldCheck {
                path: "status.indicator".into(),
                rule: FieldRule::Equals(json!("none")),
            }],
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(method: &str, url: &str) -> FlowStep {
        FlowStep {
            name: "s".into(),
            method: method.into(),
            url: url.into(),
            headers: vec![],
            body: None,
            auth: FlowAuth::None,
            extract: vec![],
            expect: Contract::default(),
        }
    }

    #[test]
    fn flows_are_checked_before_saving() {
        assert!(validate_steps(&[], false, false).is_err());
        assert!(
            validate_steps(&vec![step("GET", "https://a"); MAX_STEPS + 1], false, false).is_err()
        );
        assert!(validate_steps(&[step("TRACE", "https://a")], false, false).is_err());
        assert!(validate_steps(&[step("GET", "ftp://a")], false, false).is_err());
        assert!(
            validate_steps(&[step("GET", "https://a/{{id}}")], false, false).is_err(),
            "nothing sets it"
        );
        let mut first = step("GET", "https://a");
        first.extract = vec![Extract {
            var: "id".into(),
            path: "id".into(),
        }];
        assert!(validate_steps(
            &[first.clone(), step("GET", "https://a/{{id}}")],
            false,
            false
        )
        .is_ok());
        assert!(
            validate_steps(&[step("GET", "https://a/{{id}}"), first], false, false).is_err(),
            "order matters"
        );
    }

    #[test]
    fn secrets_only_go_through_auth() {
        assert!(
            validate_steps(&[step("GET", "https://a?k={{secret.KEY}}")], false, false).is_err()
        );
        let mut s = step("POST", "https://a");
        s.body = Some("{{secret.KEY}}".into());
        assert!(validate_steps(&[s], false, false).is_err());
        let mut s = step("GET", "https://a");
        s.headers = vec![("x".into(), "{{secret.KEY}}".into())];
        assert!(validate_steps(&[s], false, false).is_err());
    }

    #[test]
    fn a_schedule_only_writes_if_told() {
        assert!(validate_steps(&[step("POST", "https://a")], true, false).is_err());
        assert!(validate_steps(&[step("POST", "https://a")], true, true).is_ok());
        assert!(
            validate_steps(&[step("POST", "https://a")], false, false).is_ok(),
            "by hand is fine"
        );
        assert!(validate_steps(&[step("GET", "https://a")], true, false).is_ok());
    }

    #[test]
    fn templates_fill_or_fail() {
        let vars = HashMap::from([("id".to_string(), "7".to_string())]);
        assert_eq!(interpolate("/a/{{id}}/{{ id }}", &vars).unwrap(), "/a/7/7");
        assert!(interpolate("/{{nope}}", &vars).is_err());
        assert_eq!(interpolate("plain", &vars).unwrap(), "plain");
    }

    #[test]
    fn paths_reach_into_answers() {
        let v = json!({ "a": { "b": [{ "c": 1 }, { "c": 2 }] }, "t": [[5]] });
        assert_eq!(json_at(&v, "a.b[1].c"), Some(&json!(2)));
        assert_eq!(json_at(&v, "t[0][0]"), Some(&json!(5)));
        assert_eq!(json_at(&v, "a.b[9]"), None);
        assert_eq!(json_at(&v, "a.x.y"), None);
    }

    #[test]
    fn contracts_say_what_failed_without_quoting_the_answer() {
        let c = Contract {
            status: None,
            max_ms: Some(100),
            fields: vec![
                FieldCheck {
                    path: "id".into(),
                    rule: FieldRule::String,
                },
                FieldCheck {
                    path: "n".into(),
                    rule: FieldRule::Number,
                },
                FieldCheck {
                    path: "gone".into(),
                    rule: FieldRule::Exists,
                },
                FieldCheck {
                    path: "state".into(),
                    rule: FieldRule::Equals(json!("ok")),
                },
            ],
        };
        let out = check_contract(&c, 500, r#"{"id":1,"n":2,"state":"PRIVATE-VALUE"}"#, 200);
        assert_eq!(
            out,
            [
                "Expected a 2xx status, got 500",
                "Took 200 ms, more than the 100 ms allowed",
                "id isn't a string",
                "gone is missing",
                "state isn't \"ok\""
            ]
        );
        assert!(!out.join(" ").contains("PRIVATE-VALUE"));
        assert!(check_contract(&Contract::default(), 204, "", 1).is_empty());
        assert_eq!(
            check_contract(
                &Contract {
                    status: Some(404),
                    ..Default::default()
                },
                200,
                "",
                1
            ),
            ["Expected status 404, got 200"]
        );
        assert_eq!(
            check_contract(
                &Contract {
                    fields: vec![FieldCheck {
                        path: "a".into(),
                        rule: FieldRule::Exists
                    }],
                    ..Default::default()
                },
                200,
                "<html>",
                1
            )
            .len(),
            1
        );
    }

    #[test]
    fn values_carry_or_the_step_fails() {
        let mut vars = HashMap::new();
        let ex = vec![
            Extract {
                var: "id".into(),
                path: "a.id".into(),
            },
            Extract {
                var: "n".into(),
                path: "n".into(),
            },
        ];
        assert!(extract_vars(&ex, r#"{"a":{"id":"x"},"n":3}"#, &mut vars).is_empty());
        assert_eq!((vars["id"].as_str(), vars["n"].as_str()), ("x", "3"));
        assert_eq!(
            extract_vars(&ex, r#"{"a":{"id":null},"n":3}"#, &mut HashMap::new()).len(),
            1,
            "null is no value"
        );
        assert_eq!(extract_vars(&ex, "nope", &mut HashMap::new()).len(), 1);
    }

    #[test]
    fn tasks_wait_for_repeats_and_never_come_from_vendors() {
        assert!(
            !should_open_task(FlowKind::Check, 1, false, Some(1)),
            "a blip"
        );
        assert!(should_open_task(FlowKind::Check, 2, false, Some(1)));
        assert!(
            !should_open_task(FlowKind::Check, 5, true, Some(1)),
            "one at a time"
        );
        assert!(!should_open_task(FlowKind::Vendor, 9, false, Some(3)));
        assert!(
            !should_open_task(FlowKind::Check, 9, false, None),
            "no owner"
        );
        assert!(
            !should_open_task(FlowKind::Check, 9, false, Some(0)),
            "Shadow"
        );
    }

    #[test]
    fn rings_take_the_worst_and_passing_proves_little() {
        use FlowKind::*;
        use FlowStatus::*;
        assert_eq!(
            with_flows(Health::Unchecked, [(Check, Passed)]),
            Health::Unchecked
        );
        assert_eq!(
            with_flows(Health::Unchecked, [(Check, Failed)]),
            Health::Red
        );
        assert_eq!(with_flows(Health::Ok, [(Vendor, Failed)]), Health::Amber);
        assert_eq!(with_flows(Health::Red, [(Vendor, Failed)]), Health::Red);
        assert_eq!(with_flows(Health::Amber, [(Check, Never)]), Health::Amber);
    }

    #[test]
    fn known_vendors_get_a_status_step() {
        let s = vendor_status_step(" GitHub ").unwrap();
        assert_eq!(s.url, "https://www.githubstatus.com/api/v2/status.json");
        assert!(validate_steps(&[s], true, false).is_ok());
        assert!(
            vendor_status_step("stripe").is_none(),
            "its page doesn't answer this way"
        );
    }
}
