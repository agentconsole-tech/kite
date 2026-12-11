//! Onboarding tour for the Map (plan/v2 04-roadmap M6 "Onboarding tour mode"). Walks a new hire
//! node by node, in scan order, using only what the Map already recorded: kind, tech, path,
//! routes, source anchors, owner and neighbours. The narration is assembled deterministically;
//! no model is called.

use std::collections::HashMap;

use agent_map::{Anchor, NodeKind, RepoMap, Route};
use org_core::Result;
use org_store::OrgStore;
use serde::Serialize;

/// One stop on the tour.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TourStop {
    pub id: String,
    pub repo_path: String,
    pub kind: NodeKind,
    pub label: String,
    pub tech: String,
    pub path: String,
    pub routes: Vec<Route>,
    pub anchors: Vec<Anchor>,
    pub owner_name: Option<String>,
    /// Labels of parts this one uses.
    pub outgoing: Vec<String>,
    /// Labels of parts that use this one.
    pub incoming: Vec<String>,
    pub narration: String,
}

fn neighbours(map: &RepoMap, id: &str) -> (Vec<String>, Vec<String>) {
    let labels: HashMap<&str, &str> = map
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.label.as_str()))
        .collect();
    let outgoing = map
        .edges
        .iter()
        .filter(|e| e.from == id)
        .map(|e| {
            labels
                .get(e.to.as_str())
                .copied()
                .unwrap_or(e.to.as_str())
                .to_string()
        })
        .collect();
    let incoming = map
        .edges
        .iter()
        .filter(|e| e.to == id)
        .map(|e| {
            labels
                .get(e.from.as_str())
                .copied()
                .unwrap_or(e.from.as_str())
                .to_string()
        })
        .collect();
    (outgoing, incoming)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_map::{Anchor, EdgeEvidence, MapEdge, MapNode, RepoMap, Route};
    use org_core::{Actor, AgentRole};
    use org_store::agents::NewAgent;
    use org_store::orgs::NewOrg;

    fn board() -> Actor {
        Actor::Board("user-1".into())
    }

    #[test]
    fn the_tour_walks_every_node_with_its_neighbours_and_owner() {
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
                NewAgent {
                    org_id: org.id.clone(),
                    name: "Ada".into(),
                    role: AgentRole::Engineer,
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
                    id: "service:web".into(),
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
                    id: "store:db".into(),
                    kind: NodeKind::Store,
                    label: "Postgres".into(),
                    tech: "Postgres".into(),
                    path: String::new(),
                    anchors: vec![],
                    routes: vec![],
                    x: 0,
                    y: 0,
                },
            ],
            edges: vec![MapEdge {
                from: "service:web".into(),
                to: "store:db".into(),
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
                2,
                1,
            )
            .unwrap();
        store
            .set_map_owner(&board(), &org.id, "/repo", "service:web", Some(&agent.id))
            .unwrap();

        let stops = build(&store, &org.id).unwrap();
        assert_eq!(stops.len(), 2);
        assert_eq!(
            (stops[0].label.as_str(), stops[0].owner_name.as_deref()),
            ("Web", Some("Ada"))
        );
        assert!(stops[0].narration.contains("uses Postgres"));
        assert_eq!(stops[1].incoming, vec!["Web"]);
        assert!(stops[1].narration.contains("Web"));
    }
}

fn join(items: &[String]) -> String {
    match items {
        [] => "nothing else in the scan".into(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} and {}", rest.join(", ")),
    }
}

/// Build the ordered tour for `org_id`.
pub fn build(store: &OrgStore, org_id: &str) -> Result<Vec<TourStop>> {
    let agents = store.agents(org_id)?;
    let names: HashMap<String, String> = agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();
    let owners: HashMap<(String, String), String> = store
        .map_owners(org_id)?
        .into_iter()
        .map(|o| ((o.repo_path, o.node_id), o.agent_id))
        .collect();
    let mut stops = Vec::new();
    for snapshot in store.map_snapshots(org_id)? {
        let Ok(map) = serde_json::from_str::<RepoMap>(&snapshot.map) else {
            continue;
        };
        for node in &map.nodes {
            let (outgoing, incoming) = neighbours(&map, &node.id);
            let owner_name = owners
                .get(&(snapshot.repo_path.clone(), node.id.clone()))
                .and_then(|id| names.get(id))
                .cloned();
            let owner = owner_name
                .as_ref()
                .map(|n| format!(" {n} owns this part."))
                .unwrap_or_default();
            let narration =
                match node.kind {
                    NodeKind::Service => {
                        format!(
                    "{} is a {} service in {}. It serves {} route{}. It uses {}. {} part{}.{}",
                    node.label,
                    node.tech,
                    if node.path == "." { "the repo root" } else { &node.path },
                    node.routes.len(),
                    if node.routes.len() == 1 { "" } else { "s" },
                    join(&outgoing),
                    incoming.len(),
                    if incoming.len() == 1 { " other" } else { "s of the system use" },
                    owner
                )
                    }
                    NodeKind::Store => format!(
                        "{} is a {} data store. {}.{}",
                        node.label,
                        node.tech,
                        join(&incoming),
                        owner
                    ),
                    NodeKind::Vendor => format!(
                        "{} is a third-party vendor. {}.{}",
                        node.label,
                        join(&incoming),
                        owner
                    ),
                };
            stops.push(TourStop {
                id: node.id.clone(),
                repo_path: snapshot.repo_path.clone(),
                kind: node.kind,
                label: node.label.clone(),
                tech: node.tech.clone(),
                path: node.path.clone(),
                routes: node.routes.clone(),
                anchors: node.anchors.clone(),
                owner_name,
                outgoing,
                incoming,
                narration,
            });
        }
    }
    Ok(stops)
}
