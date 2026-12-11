//! Routines: repeatable work for an agent (`server/src/services/
//! routines.ts`, `packages/shared/src/routine-variables.ts`; features
//! `routines/{definition, triggers, run-now, history, management}`).
//!
//! A routine is a task template (title, request, agent, project, priority)
//! with `{{variables}}`. Firing it, on a schedule or with **Run now**,
//! creates a task from the template. The rules here are pure:
//!
//! - **Variables** ([`extract_names`](crate::routines::extract_names), [`sync_variables`](crate::routines::sync_variables), [`resolve_inputs`](crate::routines::resolve_inputs),
//!   [`interpolate`](crate::routines::interpolate)): `{{name}}` placeholders become variables (text by
//!   default, `date` for names ending in `Date`); `{{date}}` and
//!   `{{timestamp}}` are built in. Inputs are checked against each
//!   variable's type before anything is created.
//! - **Overlap** ([`dispatch`](crate::routines::dispatch)): when the routine's previous task is still
//!   open, `coalesce_if_active` (default) links the firing to it,
//!   `skip_if_active` records a skip, `always_enqueue` creates another task.
//! - **Missed firings** ([`plan_fires`](crate::routines::plan_fires)): `skip_missed` (default) fires once
//!   however late; `enqueue_missed_with_cap` fires once per missed
//!   occurrence, at most [`MAX_CATCH_UP_RUNS`](crate::routines::MAX_CATCH_UP_RUNS), then skips the rest. Either
//!   way the next time is computed from the schedule, so nothing drifts.
//!
//! Kite differences: schedules use `agent_core::Recurrence` (once, daily,
//! weekdays, weekly, every N hours, local wall-clock, DST-safe), the same
//! math as Kite's Scheduler, instead of cron strings. Webhook triggers are
//! `org_core::webhooks`; the API trigger is the CLI's `routine.run`.

use std::collections::BTreeMap;

use agent_core::Recurrence;
use chrono::{Local, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{OrgError, Result};
use crate::model::Timestamp;

str_enum!(
    /// Whether a routine fires.
    RoutineStatus {
        Active => "active",
        /// Kept, but triggers don't fire (Run now still works).
        Paused => "paused",
        /// Hidden from the list; nothing fires.
        Archived => "archived",
    }
);

str_enum!(
    /// What a firing does while the routine's previous task is still open.
    ConcurrencyPolicy {
        /// Link the firing to the open task instead of creating another.
        CoalesceIfActive => "coalesce_if_active",
        /// Create a new task anyway.
        AlwaysEnqueue => "always_enqueue",
        /// Record the firing as skipped.
        SkipIfActive => "skip_if_active",
    }
);

str_enum!(
    /// What happens to occurrences missed while Kite was closed.
    CatchUpPolicy {
        /// Fire once, however many were missed.
        SkipMissed => "skip_missed",
        /// Fire once per missed occurrence, up to [`MAX_CATCH_UP_RUNS`].
        EnqueueMissedWithCap => "enqueue_missed_with_cap",
    }
);

str_enum!(
    /// How one firing ended up.
    RoutineRunStatus {
        /// A task was created.
        TaskCreated => "task_created",
        /// Linked to the routine's still-open task.
        Coalesced => "coalesced",
        /// Not run (still-open task, or the routine, project or org is paused).
        Skipped => "skipped",
        /// Couldn't create the task (the reason is saved).
        Failed => "failed",
    }
);

str_enum!(
    /// What fired a routine.
    RoutineSource {
        Schedule => "schedule",
        /// Run now.
        Manual => "manual",
        /// A signed webhook delivery (`org_core::webhooks`).
        Webhook => "webhook",
    }
);

/// Most missed occurrences replayed by `enqueue_missed_with_cap` (the cap).
pub const MAX_CATCH_UP_RUNS: u32 = 25;

/// Built-in variables, filled in at firing time.
pub const BUILTIN_VARIABLES: [&str; 2] = ["date", "timestamp"];

// ─── Variables ───────────────────────────────────────────────────────────────

/// The input a variable takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariableType {
    Text,
    Textarea,
    Number,
    Boolean,
    /// One of `options`.
    Select,
    /// `YYYY-MM-DD`.
    Date,
}

/// One `{{name}}` input of a routine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(rename = "type")]
    pub kind: VariableType,
    /// Used when Run now leaves it empty, and for scheduled firings.
    #[serde(default)]
    pub default_value: Option<Value>,
    #[serde(default = "yes")]
    pub required: bool,
    /// Choices for `select`.
    #[serde(default)]
    pub options: Vec<String>,
}

fn yes() -> bool {
    true
}

/// `{{ name }}`, tolerating `\_` (Markdown editors escape underscores).
fn matcher() -> regex::Regex {
    regex::Regex::new(r"\{\{\s*([A-Za-z](?:\\_|[A-Za-z0-9_])*)\s*\}\}").expect("static regex")
}

/// Letters, digits and `_`, starting with a letter.
pub fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Placeholder names in `templates`, first appearance order, no duplicates.
pub fn extract_names(templates: &[&str]) -> Vec<String> {
    let re = matcher();
    let mut out: Vec<String> = Vec::new();
    for t in templates {
        for c in re.captures_iter(t) {
            let name = c[1].replace("\\_", "_");
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// The variable list for these templates: existing definitions are kept, new
/// placeholders get a default (required text; `date` for names ending in
/// `Date`), and variables no longer used are dropped. Built-ins are never listed.
pub fn sync_variables(templates: &[&str], existing: &[Variable]) -> Vec<Variable> {
    extract_names(templates)
        .into_iter()
        .filter(|n| !BUILTIN_VARIABLES.contains(&n.as_str()))
        .map(|name| {
            existing
                .iter()
                .find(|v| v.name == name)
                .cloned()
                .unwrap_or_else(|| Variable {
                    kind: if name.len() > 4 && name.ends_with("Date") {
                        VariableType::Date
                    } else {
                        VariableType::Text
                    },
                    name,
                    label: None,
                    default_value: None,
                    required: true,
                    options: Vec::new(),
                })
        })
        .collect()
}

/// Are these definitions usable (names, select options, defaults of the right type)?
pub fn validate_variables(vars: &[Variable]) -> Result<()> {
    for (i, v) in vars.iter().enumerate() {
        if !is_valid_name(&v.name) {
            return Err(OrgError::invalid(format!(
                "`{}` isn't a valid variable name (letters, digits, _; start with a letter)",
                v.name
            )));
        }
        if BUILTIN_VARIABLES.contains(&v.name.as_str()) {
            return Err(OrgError::invalid(format!(
                "`{}` is built in; pick another name",
                v.name
            )));
        }
        if vars[..i].iter().any(|w| w.name == v.name) {
            return Err(OrgError::invalid(format!(
                "Variable `{}` is defined twice",
                v.name
            )));
        }
        if v.kind == VariableType::Select && v.options.iter().all(|o| o.trim().is_empty()) {
            return Err(OrgError::invalid(format!(
                "Give `{}` at least one option",
                v.name
            )));
        }
        if let Some(d) = v.default_value.as_ref().filter(|d| !d.is_null()) {
            coerce(v, d)
                .map_err(|e| OrgError::invalid(format!("Default for `{}`: {e}", v.name)))?;
        }
    }
    Ok(())
}

fn valid_date(s: &str) -> bool {
    s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

/// One input as the text that goes into the task, or why it doesn't fit.
fn coerce(v: &Variable, value: &Value) -> std::result::Result<String, String> {
    let text = match value {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    match v.kind {
        VariableType::Text | VariableType::Textarea => Ok(text),
        VariableType::Number => text
            .parse::<f64>()
            .map(|_| text.clone())
            .map_err(|_| "needs a number".to_string()),
        VariableType::Boolean => match text.as_str() {
            "true" | "false" => Ok(text),
            _ => Err("needs yes or no".into()),
        },
        VariableType::Select if v.options.contains(&text) => Ok(text),
        VariableType::Select => Err(format!("must be one of: {}", v.options.join(", "))),
        VariableType::Date if valid_date(&text) => Ok(text),
        VariableType::Date => Err("needs a date (YYYY-MM-DD)".into()),
    }
}

/// Built-in values at `now`: `date` = `2026-10-29` (UTC), `timestamp` = `October 29, 2026 at 3:05 PM UTC`.
pub fn builtin_values(now: Timestamp) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("date".to_string(), now.format("%Y-%m-%d").to_string()),
        (
            "timestamp".to_string(),
            now.format("%B %-d, %Y at %-I:%M %p UTC").to_string(),
        ),
    ])
}

/// Every value a firing uses: inputs checked against their variables
/// (defaults fill gaps; a missing required value or an unknown name is an
/// error), plus the built-ins.
pub fn resolve_inputs(
    vars: &[Variable],
    provided: &BTreeMap<String, Value>,
    now: Timestamp,
) -> Result<BTreeMap<String, String>> {
    if let Some(unknown) = provided
        .keys()
        .find(|k| !vars.iter().any(|v| &v.name == *k))
    {
        return Err(OrgError::invalid(format!(
            "`{unknown}` isn't a variable of this routine"
        )));
    }
    let mut out = builtin_values(now);
    for v in vars {
        let given = provided.get(&v.name).filter(|x| {
            !matches!(x, Value::Null) && x.as_str().is_none_or(|s| !s.trim().is_empty())
        });
        let value = given.or(v.default_value.as_ref().filter(|d| !d.is_null()));
        let label = v.label.clone().unwrap_or_else(|| v.name.clone());
        match value {
            Some(x) => {
                let text = coerce(v, x).map_err(|e| OrgError::invalid(format!("{label} {e}")))?;
                out.insert(v.name.clone(), text);
            }
            None if v.required => return Err(OrgError::invalid(format!("{label} is required"))),
            None => {
                out.insert(v.name.clone(), String::new());
            }
        }
    }
    Ok(out)
}

/// Replace `{{name}}` with its value; unknown placeholders stay as written.
pub fn interpolate(template: &str, values: &BTreeMap<String, String>) -> String {
    matcher()
        .replace_all(template, |c: &regex::Captures<'_>| {
            let name = c[1].replace("\\_", "_");
            values
                .get(&name)
                .cloned()
                .unwrap_or_else(|| c[0].to_string())
        })
        .into_owned()
}

// ─── Firing ──────────────────────────────────────────────────────────────────

/// What one firing does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    /// Create a task.
    Create,
    /// Link to the open task.
    Coalesce,
    /// Record a skip.
    Skip,
}

/// What to do given the overlap policy and whether the routine's previous task is still open.
pub fn dispatch(policy: ConcurrencyPolicy, open_task: bool) -> Dispatch {
    match (open_task, policy) {
        (false, _) | (true, ConcurrencyPolicy::AlwaysEnqueue) => Dispatch::Create,
        (true, ConcurrencyPolicy::CoalesceIfActive) => Dispatch::Coalesce,
        (true, ConcurrencyPolicy::SkipIfActive) => Dispatch::Skip,
    }
}

/// How many times a due trigger fires now, and when it's next due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fires {
    pub count: u32,
    /// `None` when the schedule has no future occurrence (a past `Once`).
    pub next_run_at: Option<Timestamp>,
}

/// A trigger was due at `due` (≤ `now`). `next` gives the occurrence strictly
/// after a time.
pub fn plan_fires(
    due: Timestamp,
    now: Timestamp,
    policy: CatchUpPolicy,
    next: impl Fn(Timestamp) -> Option<Timestamp>,
) -> Fires {
    match policy {
        CatchUpPolicy::SkipMissed => Fires {
            count: 1,
            next_run_at: next(now),
        },
        CatchUpPolicy::EnqueueMissedWithCap => {
            let mut count = 0;
            let mut cursor = Some(due);
            while let Some(c) = cursor.filter(|c| *c <= now && count < MAX_CATCH_UP_RUNS) {
                count += 1;
                cursor = next(c);
            }
            // Past the cap: the rest are skipped, not replayed later.
            let next_run_at = match cursor {
                Some(c) if c <= now => next(now),
                other => other,
            };
            Fires { count, next_run_at }
        }
    }
}

fn hm(hour: u32, minute: u32) -> String {
    format!("{hour:02}:{minute:02}")
}

/// A schedule in words, in local time ("Weekdays at 09:00").
pub fn describe_recurrence(r: &Recurrence) -> String {
    match r {
        Recurrence::Once { at } => {
            let local = at.with_timezone(&Local);
            format!(
                "Once on {} at {}",
                local.format("%-d %b %Y"),
                hm(local.hour(), local.minute())
            )
        }
        Recurrence::Daily { hour, minute } => format!("Every day at {}", hm(*hour, *minute)),
        Recurrence::Weekdays { hour, minute } => format!("Weekdays at {}", hm(*hour, *minute)),
        Recurrence::Weekly {
            weekday,
            hour,
            minute,
        } => {
            let day = match weekday.num_days_from_monday() {
                0 => "Mondays",
                1 => "Tuesdays",
                2 => "Wednesdays",
                3 => "Thursdays",
                4 => "Fridays",
                5 => "Saturdays",
                _ => "Sundays",
            };
            format!("{day} at {}", hm(*hour, *minute))
        }
        Recurrence::EveryHours { hours: 1 } => "Every hour".into(),
        Recurrence::EveryHours { hours } => format!("Every {hours} hours"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};
    use serde_json::json;

    fn var(name: &str, kind: VariableType) -> Variable {
        Variable {
            name: name.into(),
            label: None,
            kind,
            default_value: None,
            required: true,
            options: vec![],
        }
    }

    fn now() -> Timestamp {
        Utc.with_ymd_and_hms(2026, 10, 29, 15, 5, 0).unwrap()
    }

    #[test]
    fn placeholders_become_variables() {
        let names = extract_names(&[
            "Review {{repo}} for {{ pr\\_url }}",
            "Since {{startDate}}, see {{repo}} {{date}}",
        ]);
        assert_eq!(names, ["repo", "pr_url", "startDate", "date"]);
        let kept = Variable {
            label: Some("Repository".into()),
            ..var("repo", VariableType::Select)
        };
        let synced = sync_variables(
            &["{{repo}} {{startDate}} {{timestamp}}"],
            &[kept.clone(), var("gone", VariableType::Text)],
        );
        assert_eq!(
            synced.len(),
            2,
            "built-ins and unused variables are dropped"
        );
        assert_eq!(synced[0], kept, "existing definitions are kept");
        assert_eq!(
            synced[1].kind,
            VariableType::Date,
            "…Date names default to date"
        );
        assert!(
            is_valid_name("a_1")
                && !is_valid_name("1a")
                && !is_valid_name("a-b")
                && !is_valid_name("")
        );
    }

    #[test]
    fn inputs_are_checked_before_anything_is_created() {
        let vars = vec![
            var("repo", VariableType::Text),
            Variable {
                options: vec!["low".into(), "high".into()],
                ..var("level", VariableType::Select)
            },
            Variable {
                required: false,
                ..var("count", VariableType::Number)
            },
            Variable {
                default_value: Some(json!("2026-11-01")),
                ..var("dueDate", VariableType::Date)
            },
        ];
        validate_variables(&vars).unwrap();
        let ok = resolve_inputs(
            &vars,
            &BTreeMap::from([
                ("repo".into(), json!(" kite ")),
                ("level".into(), json!("high")),
            ]),
            now(),
        )
        .unwrap();
        assert_eq!(ok["repo"], "kite");
        assert_eq!(ok["count"], "");
        assert_eq!(ok["dueDate"], "2026-11-01", "default fills the gap");
        assert_eq!(ok["date"], "2026-10-29");
        assert_eq!(ok["timestamp"], "October 29, 2026 at 3:05 PM UTC");

        let err =
            |m: BTreeMap<String, Value>| resolve_inputs(&vars, &m, now()).unwrap_err().to_string();
        assert!(err(BTreeMap::from([("level".into(), json!("high"))])).contains("repo is required"));
        assert!(
            err(BTreeMap::from([
                ("repo".into(), json!("  ")),
                ("level".into(), json!("high"))
            ]))
            .contains("required"),
            "blank is missing"
        );
        assert!(err(BTreeMap::from([
            ("repo".into(), json!("k")),
            ("level".into(), json!("medium"))
        ]))
        .contains("one of"));
        assert!(err(BTreeMap::from([
            ("repo".into(), json!("k")),
            ("level".into(), json!("low")),
            ("count".into(), json!("many"))
        ]))
        .contains("number"));
        assert!(err(BTreeMap::from([
            ("repo".into(), json!("k")),
            ("level".into(), json!("low")),
            ("dueDate".into(), json!("2026-02-30"))
        ]))
        .contains("date"));
        assert!(err(BTreeMap::from([
            ("repo".into(), json!("k")),
            ("level".into(), json!("low")),
            ("nope".into(), json!(1))
        ]))
        .contains("isn't a variable"));

        assert!(validate_variables(&[var("date", VariableType::Text)]).is_err());
        assert!(
            validate_variables(&[var("a", VariableType::Text), var("a", VariableType::Text)])
                .is_err()
        );
        assert!(validate_variables(&[var("s", VariableType::Select)]).is_err());
        assert!(validate_variables(&[Variable {
            default_value: Some(json!("x")),
            ..var("n", VariableType::Number)
        }])
        .is_err());
    }

    #[test]
    fn interpolation_fills_known_names_only() {
        let values = BTreeMap::from([
            ("repo".to_string(), "kite".to_string()),
            ("pr_url".to_string(), "#12".to_string()),
        ]);
        assert_eq!(
            interpolate("Review {{repo}} ({{ pr\\_url }}) {{other}}", &values),
            "Review kite (#12) {{other}}"
        );
    }

    #[test]
    fn overlap_policies() {
        use ConcurrencyPolicy::*;
        assert_eq!(dispatch(CoalesceIfActive, false), Dispatch::Create);
        assert_eq!(dispatch(CoalesceIfActive, true), Dispatch::Coalesce);
        assert_eq!(dispatch(SkipIfActive, true), Dispatch::Skip);
        assert_eq!(dispatch(AlwaysEnqueue, true), Dispatch::Create);
    }

    #[test]
    fn missed_firings() {
        let hourly = |t: Timestamp| Some(t + Duration::hours(1));
        let due = now() - Duration::minutes(30) - Duration::hours(4); // 5 occurrences ≤ now
        let once = plan_fires(due, now(), CatchUpPolicy::SkipMissed, hourly);
        assert_eq!(
            once,
            Fires {
                count: 1,
                next_run_at: Some(now() + Duration::hours(1))
            }
        );

        let all = plan_fires(due, now(), CatchUpPolicy::EnqueueMissedWithCap, hourly);
        assert_eq!(all.count, 5);
        assert_eq!(
            all.next_run_at,
            Some(due + Duration::hours(5)),
            "stays on the schedule's grid"
        );
        assert!(all.next_run_at.unwrap() > now());

        let long = plan_fires(
            now() - Duration::hours(100),
            now(),
            CatchUpPolicy::EnqueueMissedWithCap,
            hourly,
        );
        assert_eq!(long.count, MAX_CATCH_UP_RUNS);
        assert!(
            long.next_run_at.unwrap() > now(),
            "the rest are skipped, not replayed next tick"
        );

        let past_once = plan_fires(due, now(), CatchUpPolicy::SkipMissed, |_| None);
        assert_eq!(
            past_once,
            Fires {
                count: 1,
                next_run_at: None
            }
        );
    }

    #[test]
    fn schedules_in_words() {
        assert_eq!(
            describe_recurrence(&Recurrence::Weekdays { hour: 9, minute: 0 }),
            "Weekdays at 09:00"
        );
        assert_eq!(
            describe_recurrence(&Recurrence::Weekly {
                weekday: chrono::Weekday::Fri,
                hour: 17,
                minute: 30
            }),
            "Fridays at 17:30"
        );
        assert_eq!(
            describe_recurrence(&Recurrence::EveryHours { hours: 1 }),
            "Every hour"
        );
        assert_eq!(
            describe_recurrence(&Recurrence::EveryHours { hours: 6 }),
            "Every 6 hours"
        );
        assert!(describe_recurrence(&Recurrence::Once { at: now() }).starts_with("Once on"));
    }
}
