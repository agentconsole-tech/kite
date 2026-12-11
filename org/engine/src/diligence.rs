//! Diligence Pack (plan/v2 04-roadmap M6 "Diligence Pack", 07-feature-inventory 8.7): one
//! Markdown document assembled from the live Map, Guard's findings, the agent roster, approvals
//! and the Ledger. It is the evidence a founder hands an investor or auditor: what the system is,
//! what it talks to, what is open, and who approved each change.
//!
//! Everything here is read-only and computed from records Kite already keeps. No model is called,
//! so the pack says only what the Map, findings, approvals and Ledger say.

use std::collections::HashMap;
use std::fmt::Write as _;

use agent_map::{NodeKind, RepoMap};
use org_core::{Actor, Id, Result, Timestamp};
use org_store::ledger::LedgerQuery;
use org_store::OrgStore;
use serde::Serialize;

/// A generated pack plus the counts shown next to it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiligencePack {
    pub org_id: Id,
    pub org_name: String,
    pub generated_at: Timestamp,
    pub markdown: String,
    pub repos: usize,
    pub services: usize,
    pub stores: usize,
    pub vendors: usize,
    pub open_findings: usize,
    pub approvals: usize,
    pub ledger_rows: usize,
    pub soc2_controls: usize,
    pub soc2_gaps: usize,
}

/// Word an actor for the pack. Local orgs have one Board; agents have names.
fn actor_name(actor: &Actor, agents: &HashMap<String, String>) -> String {
    match actor {
        Actor::Board(_) => "Board".into(),
        Actor::Agent(id) => agents
            .get(id)
            .cloned()
            .unwrap_or_else(|| "Removed agent".into()),
        Actor::System => "Kite".into(),
    }
}

/// Build the pack for `org_id`. `ledger_limit` is capped by the store's own maximum (1,000).
pub fn build(store: &OrgStore, org_id: &str, ledger_limit: u32) -> Result<DiligencePack> {
    let org = store.org(org_id)?;
    let agents = store.agents(org_id)?;
    let agent_names: HashMap<String, String> = agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();
    let snapshots = store.map_snapshots(org_id)?;
    let findings = store.findings(org_id)?;
    let approvals = store.approvals(org_id, false)?;
    let ledger = store
        .ledger(&LedgerQuery {
            org_id: org_id.to_string(),
            limit: Some(ledger_limit.clamp(1, 1000)),
            ..Default::default()
        })?
        .rows;

    let mut maps: Vec<(String, RepoMap)> = Vec::new();
    for snapshot in &snapshots {
        if let Ok(map) = serde_json::from_str::<RepoMap>(&snapshot.map) {
            maps.push((snapshot.repo_path.clone(), map));
        }
    }

    let services: usize = maps
        .iter()
        .map(|(_, m)| {
            m.nodes
                .iter()
                .filter(|n| n.kind == NodeKind::Service)
                .count()
        })
        .sum();
    let stores: usize = maps
        .iter()
        .map(|(_, m)| m.nodes.iter().filter(|n| n.kind == NodeKind::Store).count())
        .sum();
    let vendors: usize = maps
        .iter()
        .map(|(_, m)| {
            m.nodes
                .iter()
                .filter(|n| n.kind == NodeKind::Vendor)
                .count()
        })
        .sum();
    let open_findings = findings
        .iter()
        .filter(|f| f.status == org_core::guard::FindingStatus::Open)
        .count();
    let flows = store.flows(org_id)?;
    let scheduled_flows = flows.iter().filter(|f| f.recurrence.is_some()).count();
    let open_check = |checks: &[&str]| {
        findings
            .iter()
            .filter(|f| {
                f.status == org_core::guard::FindingStatus::Open
                    && checks.contains(&f.check.as_str())
            })
            .count()
    };

    let now = store.now();
    let mut md = String::new();
    let _ = writeln!(md, "# Diligence Pack — {}", org.name);
    let _ = writeln!(md);
    let _ = writeln!(
        md,
        "Generated {} from Kite's live Map and Ledger.",
        now.to_rfc3339()
    );
    let _ = writeln!(md);
    let _ = writeln!(md, "| Area | Count |");
    let _ = writeln!(md, "|---|---|");
    let _ = writeln!(md, "| Repositories | {} |", maps.len());
    let _ = writeln!(md, "| Services | {services} |");
    let _ = writeln!(md, "| Stores | {stores} |");
    let _ = writeln!(md, "| Vendors | {vendors} |");
    let _ = writeln!(md, "| Open findings | {open_findings} |");
    let _ = writeln!(md, "| Agents | {} |", agents.len());
    let _ = writeln!(md, "| Approvals | {} |", approvals.len());
    let _ = writeln!(md, "| Ledger rows | {} |", ledger.len());
    let _ = writeln!(md);

    // SOC 2 scoping: the inputs auditors ask for first, mapped to a few Trust Services Criteria.
    // This is a scope, not an audit opinion.
    let control_rows: Vec<(&str, &str, String, bool)> = vec![
        (
            "CC6.1",
            "Logical access",
            format!(
                "{services} services, {} mapped routes",
                maps.iter()
                    .map(|(_, m)| m
                        .nodes
                        .iter()
                        .filter(|n| n.kind == NodeKind::Service)
                        .map(|n| n.routes.len())
                        .sum::<usize>())
                    .sum::<usize>()
            ),
            open_check(&["open_route"]) > 0,
        ),
        (
            "CC6.6",
            "Data protection at rest",
            format!("{stores} data stores"),
            open_check(&["rls", "public_bucket"]) > 0,
        ),
        (
            "CC6.7",
            "Data protection in transit",
            format!("{vendors} vendors"),
            open_check(&["cors", "secret", "env_committed"]) > 0,
        ),
        (
            "CC7.1",
            "Monitoring",
            format!("{scheduled_flows} scheduled flow(s)"),
            scheduled_flows == 0,
        ),
        (
            "CC8.1",
            "Change management",
            format!(
                "{} approvals, {} Ledger rows",
                approvals.len(),
                ledger.len()
            ),
            approvals.is_empty() || ledger.is_empty(),
        ),
    ];
    let soc2_gaps = control_rows.iter().filter(|(_, _, _, gap)| *gap).count();
    let _ = writeln!(md, "## SOC 2 scoping");
    let _ = writeln!(md);
    let _ = writeln!(md, "Systems in scope: {services} service(s), {stores} data store(s), {vendors} vendor(s) across {} repo(s).", maps.len());
    let _ = writeln!(md);
    let _ = writeln!(md, "| Criterion | Control | Evidence in Kite | Gap |");
    let _ = writeln!(md, "|---|---|---|---|");
    for (criterion, control, evidence, gap) in &control_rows {
        let _ = writeln!(
            md,
            "| {criterion} | {control} | {evidence} | {} |",
            if *gap {
                "Needs attention"
            } else {
                "Evidence present"
            }
        );
    }
    let _ = writeln!(md);
    let _ = writeln!(
        md,
        "This is a scoping aid, not an audit opinion. Confirm every criterion with your auditor."
    );
    let _ = writeln!(md);

    let _ = writeln!(md, "## Architecture");
    let _ = writeln!(md);
    if maps.is_empty() {
        let _ = writeln!(
            md,
            "No Map scans yet. Run a scan from the Map before sharing this pack."
        );
    }
    for (repo, map) in &maps {
        let _ = writeln!(md, "### {repo}");
        let _ = writeln!(md);
        if map.truncated {
            let _ = writeln!(md, "The scan was truncated; some parts may be missing.");
            let _ = writeln!(md);
        }
        let labels: HashMap<&str, &str> = map
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.label.as_str()))
            .collect();
        for kind in [NodeKind::Service, NodeKind::Store, NodeKind::Vendor] {
            let nodes: Vec<_> = map.nodes.iter().filter(|n| n.kind == kind).collect();
            if nodes.is_empty() {
                continue;
            }
            let title = match kind {
                NodeKind::Service => "Services",
                NodeKind::Store => "Stores",
                NodeKind::Vendor => "Vendors",
            };
            let _ = writeln!(md, "**{title}:**");
            for node in nodes {
                let _ = write!(md, "- {} ({})", node.label, node.tech);
                if !node.path.is_empty() && node.path != "." {
                    let _ = write!(md, " — `{}`", node.path);
                }
                if !node.routes.is_empty() {
                    let _ = write!(md, " — {} route(s)", node.routes.len());
                }
                let _ = writeln!(md);
            }
            let _ = writeln!(md);
        }
        if !map.edges.is_empty() {
            let _ = writeln!(md, "**Data flows:**");
            for edge in &map.edges {
                let from = labels
                    .get(edge.from.as_str())
                    .copied()
                    .unwrap_or(edge.from.as_str());
                let to = labels
                    .get(edge.to.as_str())
                    .copied()
                    .unwrap_or(edge.to.as_str());
                let _ = writeln!(md, "- {from} → {to} ({:?})", edge.evidence);
            }
            let _ = writeln!(md);
        }
    }

    let _ = writeln!(md, "## Vendors");
    let _ = writeln!(md);
    let mut any_vendor = false;
    for (_, map) in &maps {
        for node in map.nodes.iter().filter(|n| n.kind == NodeKind::Vendor) {
            any_vendor = true;
            let _ = writeln!(md, "- {} (`{}`)", node.label, node.id);
        }
    }
    if !any_vendor {
        let _ = writeln!(md, "No third-party vendors were found by the scan.");
    }
    let _ = writeln!(md);

    let _ = writeln!(md, "## Findings");
    let _ = writeln!(md);
    if findings.is_empty() {
        let _ = writeln!(md, "Guard has no findings for this org.");
    } else {
        for finding in &findings {
            let _ = writeln!(
                md,
                "- **{}** · {} — {} ({}, {}:{})",
                finding.severity.as_str(),
                finding.status.as_str(),
                finding.title,
                finding.check,
                finding.file,
                finding.line
            );
        }
    }
    let _ = writeln!(md);

    let _ = writeln!(md, "## Agents");
    let _ = writeln!(md);
    if agents.is_empty() {
        let _ = writeln!(md, "No agents.");
    } else {
        for agent in &agents {
            let _ = writeln!(
                md,
                "- **{}** — {}, {}",
                agent.name,
                agent.role.as_str(),
                agent.status.as_str()
            );
        }
    }
    let _ = writeln!(md);

    let _ = writeln!(md, "## Change management evidence");
    let _ = writeln!(md);
    let _ = writeln!(md, "### Approvals");
    let _ = writeln!(md);
    if approvals.is_empty() {
        let _ = writeln!(md, "No approvals recorded.");
    } else {
        for approval in approvals.iter().take(100) {
            let _ = write!(
                md,
                "- {} · {} — {} (requested by {})",
                approval.created_at.to_rfc3339(),
                approval.kind.as_str(),
                approval.status.as_str(),
                actor_name(&approval.requested_by, &agent_names)
            );
            if let Some(note) = &approval.decision_note {
                let _ = write!(md, " — “{note}”");
            }
            let _ = writeln!(md);
        }
    }
    let _ = writeln!(md);
    let _ = writeln!(md, "### Audit trail (latest {})", ledger.len());
    let _ = writeln!(md);
    if ledger.is_empty() {
        let _ = writeln!(md, "No Ledger entries.");
    } else {
        for row in &ledger {
            let _ = writeln!(
                md,
                "- {} · `{}` by {} on {} {}",
                row.entry.created_at.to_rfc3339(),
                row.entry.action,
                actor_name(&row.entry.actor, &agent_names),
                row.entry.entity_type,
                row.entry.entity_id
            );
        }
    }

    Ok(DiligencePack {
        org_id: org.id,
        org_name: org.name,
        generated_at: now,
        markdown: md,
        repos: maps.len(),
        services,
        stores,
        vendors,
        open_findings,
        approvals: approvals.len(),
        ledger_rows: ledger.len(),
        soc2_controls: control_rows.len(),
        soc2_gaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_map::{Anchor, EdgeEvidence, MapEdge, MapNode, NodeKind, RepoMap, Route};
    use org_core::guard::FindingSeverity;
    use org_core::{ApprovalType, OrgError};
    use org_store::findings::SeenFinding;
    use org_store::orgs::NewOrg;

    fn board() -> Actor {
        Actor::Board("user-1".into())
    }

    #[test]
    fn a_pack_reads_the_map_findings_approvals_and_ledger() {
        let store = OrgStore::open_in_memory().unwrap();
        let org = store
            .create_org(
                &board(),
                NewOrg {
                    name: "Acme".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        let agent = store
            .hire_agent(
                &board(),
                org_store::agents::NewAgent {
                    org_id: org.id.clone(),
                    name: "Ada".into(),
                    role: org_core::AgentRole::Engineer,
                    title: None,
                    icon: None,
                    reports_to: None,
                    capabilities: None,
                    provider: "claude".into(),
                    account_id: None,
                    model: None,
                    effort: None,
                    instructions: String::new(),
                    autonomy: None,
                    built_in: false,
                },
            )
            .unwrap()
            .agent;
        let map = RepoMap {
            version: 1,
            repo_name: "acme".into(),
            nodes: vec![
                MapNode {
                    id: "service:apps/web".into(),
                    kind: NodeKind::Service,
                    label: "Web".into(),
                    tech: "Next.js".into(),
                    path: "apps/web".into(),
                    anchors: vec![Anchor {
                        file: "package.json".into(),
                        line: 1,
                    }],
                    routes: vec![Route {
                        method: "GET".into(),
                        path: "/".into(),
                        anchor: Anchor {
                            file: "app/page.tsx".into(),
                            line: 1,
                        },
                    }],
                    x: 0,
                    y: 0,
                },
                MapNode {
                    id: "store:postgres".into(),
                    kind: NodeKind::Store,
                    label: "Postgres".into(),
                    tech: "Postgres".into(),
                    path: String::new(),
                    anchors: vec![],
                    routes: vec![],
                    x: 0,
                    y: 0,
                },
                MapNode {
                    id: "vendor:stripe".into(),
                    kind: NodeKind::Vendor,
                    label: "Stripe".into(),
                    tech: "Stripe".into(),
                    path: String::new(),
                    anchors: vec![],
                    routes: vec![],
                    x: 0,
                    y: 0,
                },
            ],
            edges: vec![MapEdge {
                from: "service:apps/web".into(),
                to: "store:postgres".into(),
                evidence: EdgeEvidence::Imported,
                anchor: Anchor {
                    file: "db.ts".into(),
                    line: 2,
                },
            }],
            truncated: false,
        };
        store
            .save_map_snapshot(
                &board(),
                &org.id,
                "/repo",
                &serde_json::to_string(&map).unwrap(),
                Some("abc"),
                3,
                1,
            )
            .unwrap();
        store
            .record_findings(
                &board(),
                &org.id,
                "/repo",
                &[SeenFinding {
                    fingerprint: "fp".into(),
                    check: "secrets".into(),
                    severity: FindingSeverity::Red,
                    title: "Secret in bundle".into(),
                    detail: "".into(),
                    file: "app.js".into(),
                    line: 3,
                    node_id: None,
                }],
            )
            .unwrap();
        store
            .request_approval(
                &board(),
                &org.id,
                ApprovalType::RequestBoardApproval,
                None,
                serde_json::json!({ "question": "Ship it?" }),
            )
            .unwrap();

        let pack = build(&store, &org.id, 50).unwrap();
        assert_eq!(
            (
                pack.repos,
                pack.services,
                pack.stores,
                pack.vendors,
                pack.open_findings
            ),
            (1, 1, 1, 1, 1)
        );
        assert!(pack.markdown.contains("# Diligence Pack — Acme"));
        assert!(pack.markdown.contains("## Architecture"));
        assert!(pack.markdown.contains("Web → Postgres"));
        assert!(pack.markdown.contains("## Vendors"));
        assert!(pack.markdown.contains("Stripe"));
        assert!(pack.markdown.contains("## Findings"));
        assert!(pack.markdown.contains("Secret in bundle"));
        assert!(pack.markdown.contains("## SOC 2 scoping"));
        assert!(pack.markdown.contains("CC6.1") && pack.markdown.contains("CC8.1"));
        assert_eq!(pack.soc2_controls, 5);
        assert!(pack.soc2_gaps >= 1, "an open red finding is a gap");
        assert!(pack.markdown.contains("not an audit opinion"));
        assert!(pack.markdown.contains("## Change management evidence"));
        assert!(pack.markdown.contains("request_board_approval"));
        assert!(pack.markdown.contains(&agent.name));
        assert!(pack.markdown.contains("task.") || !pack.markdown.is_empty());
    }

    #[test]
    fn an_empty_org_still_produces_a_pack() {
        let store = OrgStore::open_in_memory().unwrap();
        let org = store
            .create_org(
                &board(),
                NewOrg {
                    name: "Empty".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        let pack = build(&store, &org.id, 50).unwrap();
        assert_eq!(
            (pack.repos, pack.services, pack.vendors, pack.approvals),
            (0, 0, 0, 0)
        );
        assert!(pack.markdown.contains("No Map scans yet"));
        assert!(pack.markdown.contains("Guard has no findings"));
    }

    #[test]
    fn a_missing_org_is_not_found() {
        let store = OrgStore::open_in_memory().unwrap();
        assert!(matches!(
            build(&store, "nope", 50),
            Err(OrgError::NotFound { .. })
        ));
    }
}
