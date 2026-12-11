//! Company design from a plain description: the prompt Brain gets, the shape
//! it returns, and the checks that keep a model-written roster hireable.
//!
//! The Board describes what they want to build or do; one text call turns that
//! into a named company, its mission and outputs, a first goal, and the virtual
//! employees to hire. Nothing here touches the store — `org-engine` makes the
//! call, the app hires the result.

use serde::{Deserialize, Serialize};

use std::collections::HashSet;

use crate::first_run::{StarterAgent, DEFAULT_AGENT_BUDGET};
use crate::model::AgentRole;
use crate::money::Money;
use crate::{OrgError, Result};

/// A roster larger than this is a sign the model misunderstood the ask.
pub const MAX_AGENTS: usize = 100;
/// Cheapest monthly budget a designed agent can get (5 USD).
const MIN_BUDGET: Money = Money(5 * Money::MICROS_PER_DOLLAR);
/// Priciest monthly budget a designed agent can get (100 USD).
const MAX_BUDGET: Money = Money(100 * Money::MICROS_PER_DOLLAR);

/// The model-written company as the app receives it, already normalised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanyBlueprint {
    pub name: String,
    pub mission: String,
    pub outputs: Vec<String>,
    pub first_goal: String,
    pub agents: Vec<StarterAgent>,
}

/// What the model is asked to return. Every field is optional so one bad guess
/// doesn't throw the whole design away; [`normalise`] fills the gaps.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBlueprint {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    mission: Option<String>,
    #[serde(default)]
    outputs: Vec<String>,
    #[serde(default)]
    first_goal: Option<String>,
    #[serde(default)]
    agents: Vec<RawAgent>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAgent {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    lead: bool,
    #[serde(default)]
    start_first: bool,
    /// Exact `name` of the employee this one reports to; null for the lead.
    #[serde(default)]
    manager: Option<String>,
    #[serde(default)]
    monthly_budget: Option<f64>,
}

fn trimmed(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The system and user prompt for one design call.
pub fn design_prompt(brief: &str) -> (String, String) {
    let system = r#"You are Kite's company architect. The Board describes what they want to build or do, and you design the AI company that delivers it.

Return ONLY one JSON object — no prose, no markdown fence:
{
  "name": "a real company name",
  "mission": "one sentence: what this company exists to deliver",
  "outputs": ["the concrete things it should produce", "..."],
  "firstGoal": "the first outcome the team should deliver",
  "agents": [
    {
      "name": "a person's name or the role title",
      "role": "ceo|cto|cmo|cfo|security|engineer|designer|pm|qa|devops|researcher|general",
      "title": "CEO|CTO|COO|CMO|Engineer|Marketing Lead|...",
      "instructions": "one paragraph: what this employee owns, how they work, what they hand back",
      "lead": true,
      "manager": null,
      "startFirst": true,
      "monthlyBudget": 25000000
    }
  ]
}

Rules:
- Design a complete team for the business, not a dev-shop template. Use whatever functions the work needs: leadership, product/engineering, design, marketing/content, sales/partnerships, operations/finance, research, support.
- Build a real reporting tree, not a flat list. The CEO is the only lead (`lead: true`, `manager: null`, `startFirst: true`). Project and function leads (for example one Product Manager per project) report to the CEO. That project's engineers, UX, testers and designers report to their project's Product Manager. Shared functions (analyst, market research, social media, operations) report to the CEO or the closest function lead.
- Every non-lead's "manager" is the exact "name" of another employee in the same array. Never point at a name that isn't in the array, and never create a reporting loop.
- Usually 4–10 employees. Add more only when the business genuinely has more functions, or the Board asks for a specific number; never exceed 100.
- Exactly one agent is the lead: role "ceo", lead true, startFirst true. Everyone is ultimately under that lead; use "manager" for the direct reporting line.
- "role" must be one of the listed values. Use "general" for functions without a closer role (COO, operations, marketing lead, sales).
- "startFirst" may be true only for the lead and at most two employees who must act on the first goal.
- "monthlyBudget" is integer micro-dollars: 25000000 = $25/month. Keep each between 5000000 and 100000000.
- Instructions are the employee's charter, not a description of the company. Be specific and plain.
- The first goal must be something the team can start on now, not a vague aspiration.
- No empty fields, no placeholders like "My Company" or "Agent 1"."#;

    let user = format!("The Board wants:\n{brief}\n\nDesign the company.");
    (system.to_string(), user.to_string())
}

/// Pull the JSON object out of a reply that may carry a code fence or a short
/// preamble. `None` when there is no object at all.
fn json_slice(reply: &str) -> Option<&str> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    (end > start).then(|| &reply[start..=end])
}

/// Parse and normalise one model reply. Errors are worded for the Board.
pub fn parse_blueprint(reply: &str, brief: &str) -> Result<CompanyBlueprint> {
    let json = json_slice(reply)
        .ok_or_else(|| OrgError::invalid("The model didn't return a company. Try describing it again."))?;
    let raw: RawBlueprint = serde_json::from_str(json)
        .map_err(|e| OrgError::invalid(format!("The model's company didn't parse: {e}")))?;
    normalise(raw, brief)
}

fn normalise(raw: RawBlueprint, brief: &str) -> Result<CompanyBlueprint> {
    let name = trimmed(raw.name).unwrap_or_else(|| "New Company".into());
    let mission = trimmed(raw.mission).unwrap_or_else(|| {
        brief.lines().next().map(str::trim).filter(|l| !l.is_empty()).unwrap_or("A new AI company.").to_string()
    });

    let first_output = raw.outputs.iter().map(|o| o.trim()).find(|o| !o.is_empty()).map(str::to_string);
    let mut agents = Vec::new();
    for (index, ra) in raw.agents.into_iter().take(MAX_AGENTS).enumerate() {
        let title = trimmed(ra.title)
            .or_else(|| trimmed(ra.name.clone()))
            .unwrap_or_else(|| format!("Employee {}", index + 1));
        let name = trimmed(ra.name).unwrap_or_else(|| title.clone());
        if agents.iter().any(|a: &StarterAgent| a.name.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let role = ra.role.as_deref().map(str::to_ascii_lowercase).and_then(|r| AgentRole::parse(&r)).unwrap_or(AgentRole::General);
        let instructions = trimmed(ra.instructions).unwrap_or_else(|| {
            format!("You are the {title}. Own this function for the Board, keep the work small and say what you checked.")
        });
        let budget = Money(ra.monthly_budget.map(|b| b.round() as i64).unwrap_or(DEFAULT_AGENT_BUDGET.micros()));
        agents.push(StarterAgent {
            name,
            role,
            title,
            instructions,
            owns: Vec::new(),
            lead: ra.lead,
            manager: trimmed(ra.manager),
            start_first: ra.start_first,
            monthly_budget: Money(budget.micros().clamp(MIN_BUDGET.micros(), MAX_BUDGET.micros())),
            provider: "claude".into(),
            model: None,
            account_id: None,
            environment_id: None,
        });
    }

    if agents.is_empty() {
        return Err(OrgError::invalid("The model didn't propose any employees. Try describing the company again."));
    }

    // Exactly one lead, and it must be a CEO: planning looks up the CEO, so a
    // model that marks a CTO as lead would otherwise leave the first goal stuck.
    let lead_at = agents.iter().position(|a| a.role == AgentRole::Ceo).unwrap_or(0);
    for (index, agent) in agents.iter_mut().enumerate() {
        agent.lead = index == lead_at;
        agent.start_first = agent.lead || (index != lead_at && agent.start_first);
    }
    if agents[lead_at].role != AgentRole::Ceo {
        agents[lead_at].role = AgentRole::Ceo;
        if agents[lead_at].title.eq_ignore_ascii_case("employee 1") {
            agents[lead_at].title = "CEO".into();
        }
    }
    // The lead must be first so the app can create it before its reports.
    agents.swap(0, lead_at);
    agents[0].manager = None;

    // Reporting tree: a model-written manager must be another employee; when it
    // is missing or unknown, a project-prefixed name ("Atlas Engineer") still
    // finds its own lead ("Atlas Product Manager") instead of flattening onto
    // the CEO. Only then does it fall back to the lead.
    let lead_name = agents[0].name.clone();
    let roster: Vec<(String, AgentRole, String)> = agents
        .iter()
        .map(|a| (a.name.clone(), a.role, a.title.clone()))
        .collect();
    let infer_manager = |name: &str| -> Option<String> {
        let mut words = name.split_whitespace();
        let prefix = words.next()?;
        if words.next().is_none() {
            return None;
        }
        let prefix = format!("{} ", prefix.to_lowercase());
        let candidates: Vec<&(String, AgentRole, String)> = roster
            .iter()
            .filter(|(other, _, _)| other.to_lowercase().starts_with(&prefix) && !other.eq_ignore_ascii_case(name))
            .collect();
        candidates
            .iter()
            .find(|(_, role, title)| {
                *role == AgentRole::Pm
                    || title.to_lowercase().contains("product manager")
                    || title.to_lowercase().contains("project manager")
            })
            .or_else(|| {
                candidates.iter().find(|(_, _, title)| {
                    let title = title.to_lowercase();
                    title.contains("lead") || title.contains("head")
                })
            })
            .map(|(other, _, _)| other.clone())
    };
    for agent in agents.iter_mut().skip(1) {
        if agent.role == AgentRole::Ceo {
            // Only the lead is a CEO; a project's chief is a functional lead.
            agent.role = AgentRole::General;
        }
        let wanted = agent.manager.as_deref().map(str::trim).filter(|m| !m.is_empty());
        let canonical = wanted.and_then(|m| {
            let lower = m.to_lowercase();
            if lower == agent.name.to_lowercase() {
                return None;
            }
            roster.iter().find(|(n, _, _)| n.to_lowercase() == lower).map(|(n, _, _)| n.clone())
        });
        agent.manager = Some(canonical.or_else(|| infer_manager(&agent.name)).unwrap_or_else(|| lead_name.clone()));
    }
    for index in 1..agents.len() {
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(agents[index].name.to_lowercase());
        let mut current = agents[index].manager.clone();
        while let Some(name) = current {
            let lower = name.to_lowercase();
            if !seen.insert(lower.clone()) {
                agents[index].manager = Some(lead_name.clone());
                break;
            }
            current = agents
                .iter()
                .find(|a| a.name.to_lowercase() == lower)
                .and_then(|a| a.manager.clone());
        }
    }

    let first_goal = trimmed(raw.first_goal)
        .or_else(|| first_output.as_ref().map(|o| format!("Deliver {o}")))
        .unwrap_or_else(|| "Deliver the first output".into());

    let mut outputs: Vec<String> = raw
        .outputs
        .into_iter()
        .map(|o| o.trim().to_string())
        .filter(|o| !o.is_empty())
        .take(8)
        .collect();
    if outputs.is_empty() {
        outputs.push(first_goal.clone());
    }

    Ok(CompanyBlueprint { name, mission, outputs, first_goal, agents })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fenced_reply_parses_and_one_lead_wins() {
        let reply = r#"Here you go:
```json
{"name":"Northwind","mission":"Ship paid plans.","outputs":["A launched paid plan"],
 "firstGoal":"Launch the paid plan",
 "agents":[
  {"name":"Ada","role":"cto","title":"CTO","instructions":"Own engineering.","lead":true},
  {"name":"Bo","role":"ceo","title":"CEO","instructions":"Run the company."},
  {"name":"Cy","role":"marketing","title":"Marketing Lead","instructions":"Own growth."}
 ]}
```"#;
        let plan = parse_blueprint(reply, "a paid SaaS").unwrap();
        assert_eq!(plan.name, "Northwind");
        assert_eq!(plan.first_goal, "Launch the paid plan");
        assert_eq!(plan.agents.len(), 3);
        assert_eq!(plan.agents[0].name, "Bo");
        assert_eq!(plan.agents[0].role, AgentRole::Ceo);
        assert!(plan.agents[0].lead && plan.agents[0].start_first);
        assert_eq!(plan.agents[1].role, AgentRole::Cto, "the CTO keeps its role, just not the lead flag");
        assert!(!plan.agents[1].lead);
        assert_eq!(plan.agents[2].role, AgentRole::General, "unknown role falls back");
        assert_eq!(plan.agents[2].monthly_budget, DEFAULT_AGENT_BUDGET);
    }

    #[test]
    fn missing_fields_get_safe_defaults() {
        let plan = parse_blueprint(
            r#"{"agents":[{"name":"Solo"}]}"#,
            "a research desk\nwith sources",
        )
        .unwrap();
        assert_eq!(plan.name, "New Company");
        assert!(plan.mission.starts_with("a research desk"));
        assert_eq!(plan.first_goal, "Deliver the first output");
        assert_eq!(plan.outputs, ["Deliver the first output"]);
        assert_eq!(plan.agents.len(), 1);
        assert_eq!(plan.agents[0].role, AgentRole::Ceo);
        assert!(plan.agents[0].lead);
    }

    #[test]
    fn budgets_are_clamped_and_duplicate_names_dropped() {
        let plan = parse_blueprint(
            r#"{"agents":[
                {"name":"Ada","role":"ceo","monthlyBudget":1},
                {"name":"ada","role":"engineer","monthlyBudget":50000000},
                {"name":"Bo","role":"engineer","monthlyBudget":900000000}
            ]}"#,
            "a studio",
        )
        .unwrap();
        assert_eq!(plan.agents.len(), 2);
        assert_eq!(plan.agents[0].monthly_budget, MIN_BUDGET);
        assert_eq!(plan.agents[1].monthly_budget, MAX_BUDGET);
    }

    #[test]
    fn reporting_tree_is_preserved_and_validated() {
        let reply = r#"{"agents":[
            {"name":"Portfolio CEO","role":"ceo","lead":true},
            {"name":"Atlas Product Manager","role":"pm","manager":"Portfolio CEO"},
            {"name":"Atlas Engineer","role":"engineer","manager":"Atlas Product Manager"},
            {"name":"Atlas UX Designer","role":"designer","manager":"atlas product manager"},
            {"name":"Beacon Product Manager","role":"pm","manager":"Portfolio CEO"},
            {"name":"Beacon Engineer","role":"engineer","manager":"Beacon Product Manager"},
            {"name":"Analyst","role":"researcher","manager":"Missing Person"}
        ]}"#;
        let plan = parse_blueprint(reply, "five software projects").unwrap();
        let by = |name: &str| plan.agents.iter().find(|a| a.name == name).unwrap();
        assert_eq!(plan.agents[0].name, "Portfolio CEO");
        assert!(plan.agents[0].manager.is_none());
        assert_eq!(
            by("Atlas Engineer").manager.as_deref(),
            Some("Atlas Product Manager")
        );
        assert_eq!(
            by("Atlas UX Designer").manager.as_deref(),
            Some("Atlas Product Manager"),
            "manager names match case-insensitively"
        );
        assert_eq!(
            by("Beacon Engineer").manager.as_deref(),
            Some("Beacon Product Manager"),
            "each project keeps its own lead"
        );
        assert_eq!(
            by("Analyst").manager.as_deref(),
            Some("Portfolio CEO"),
            "an unknown manager falls back to the lead"
        );
    }

    #[test]
    fn project_prefixes_infer_a_manager_when_none_is_given() {
        let plan = parse_blueprint(
            r#"{"agents":[
                {"name":"Portfolio CEO","role":"ceo","lead":true},
                {"name":"Atlas Product Manager","role":"pm"},
                {"name":"Atlas Engineer","role":"engineer"},
                {"name":"Atlas Tester","role":"qa"},
                {"name":"Beacon Product Manager","role":"pm"},
                {"name":"Beacon Engineer","role":"engineer"},
                {"name":"Analyst","role":"researcher"}
            ]}"#,
            "five software projects",
        )
        .unwrap();
        let by = |name: &str| plan.agents.iter().find(|a| a.name == name).unwrap();
        assert_eq!(by("Atlas Product Manager").manager.as_deref(), Some("Portfolio CEO"));
        assert_eq!(by("Atlas Engineer").manager.as_deref(), Some("Atlas Product Manager"));
        assert_eq!(by("Atlas Tester").manager.as_deref(), Some("Atlas Product Manager"));
        assert_eq!(by("Beacon Engineer").manager.as_deref(), Some("Beacon Product Manager"));
        assert_eq!(by("Analyst").manager.as_deref(), Some("Portfolio CEO"));
    }

    #[test]
    fn reporting_loops_fall_back_to_the_lead() {
        let plan = parse_blueprint(
            r#"{"agents":[
                {"name":"Lead","role":"ceo","lead":true},
                {"name":"A","role":"engineer","manager":"B"},
                {"name":"B","role":"engineer","manager":"A"}
            ]}"#,
            "a studio",
        )
        .unwrap();
        let by = |name: &str| plan.agents.iter().find(|a| a.name == name).unwrap();
        assert_eq!(by("A").manager.as_deref(), Some("Lead"));
        assert_eq!(by("B").manager.as_deref(), Some("A"), "B can report to A once A reports to the lead");
    }

    #[test]
    fn no_company_response_is_worded_for_the_board() {
        assert!(parse_blueprint("I can't do that.", "x").is_err());
        assert!(parse_blueprint("{\"agents\":[]}", "x").is_err());
    }
}
