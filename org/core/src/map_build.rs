//! Agent-built maps: the Board asks a company agent to read a repository and
//! draw it, beside the deterministic Map scan (`agent_map`). Kite-native (no
//! V1 org equivalent); the run follows the hidden-task pattern of status cards
//! (`crate::cases::card_request`).
//!
//! Two kinds: a repo's **system design** (services, stores, vendors, clients in
//! labelled groups) and one **data flow per service** (entry points, the
//! functions and modules a request passes through, what it reads and writes).
//! The agent saves the result with `diagram_put` under the key
//! [`document_key`](crate::map_build::document_key) gives, so Kite lays it out and
//! draws it with the icon kit. This module holds the pure parts: the kinds, the
//! key, states, and the task text. No I/O.

use crate::error::{OrgError, Result};

str_enum!(
    /// Which map a build draws.
    MapBuildKind {
        /// The whole repository: services, data, vendors, clients.
        System => "system",
        /// One service's insides: entry points, functions, reads and writes.
        Service => "service",
    }
);

str_enum!(
    /// Where a build stands.
    MapBuildState {
        /// The agent's run is in flight.
        Building => "building",
        /// The agent drew it; the document holds the map.
        Ready => "ready",
        /// The run failed, was stopped, or ended without drawing.
        Failed => "failed",
    }
);

/// Longest service id a data-flow key is made from (keys are at most 64).
const MAX_SLUG: usize = 50;

/// A service id as a key part: lowercase letters and digits, other runs → `-`.
fn slug(id: &str) -> String {
    let mut out = String::new();
    for c in id.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out: String = out.trim_end_matches('-').chars().take(MAX_SLUG).collect();
    out.trim_end_matches('-').to_string()
}

/// The document key a build must save under: `system-design`, or
/// `flow-<service slug>` for a service (which needs a non-empty service id).
/// Always a valid document key (`crate::documents::check_key`).
pub fn document_key(kind: MapBuildKind, service_id: Option<&str>) -> Result<String> {
    match kind {
        MapBuildKind::System => Ok("system-design".into()),
        MapBuildKind::Service => {
            let s = service_id.map(slug).unwrap_or_default();
            if s.is_empty() {
                return Err(OrgError::invalid("Pick the service to map"));
            }
            Ok(format!("flow-{s}"))
        }
    }
}

/// The task text for a build: what to read, what to draw, the exact key to
/// save under, and that nothing may change. `scan` is the deterministic Map
/// scan of the repo as short lines (may be empty); `service` is the service's
/// label for a data-flow build.
pub fn request(kind: MapBuildKind, repo_name: &str, key: &str, scan: &[String], service: Option<&str>) -> String {
    let mut out = match kind {
        MapBuildKind::System => format!(
            "Draw the system design of the repository {repo_name} for the Board.\n\n\
             Read the code (your file tools and the codegraph_* tools: codegraph_entry_points, codegraph_module_summary, codegraph_dependencies) and find what really runs: \
             services and apps, clients (web, mobile, CLI), databases and caches, queues and jobs, and outside services it calls. \
             Draw boxes for those and arrows for how they talk (calls, reads, writes, publishes, subscribes).\n\n\
             Put every box in a `group` so the map reads in lanes, such as \"Clients\", \"Services\", \"Data\", \"Messaging\", \"Third parties\"."
        ),
        MapBuildKind::Service => format!(
            "Draw how data flows through the service {} in the repository {repo_name}, for the Board.\n\n\
             Start from its entry points (routes, handlers, jobs, CLI commands: codegraph_entry_points) and follow a request through the main functions and modules \
             (codegraph_callees, codegraph_callers, codegraph_module_summary) to what it reads and writes (databases, caches, files, queues, outside APIs).\n\n\
             Use kind `endpoint` for entry points, `function` for functions and modules, and database/queue/external for what they touch. \
             Group boxes by layer, such as \"Entry points\", \"Logic\", \"Data\", \"Outside\".",
            service.unwrap_or("(unnamed)")
        ),
    };
    if !scan.is_empty() {
        out.push_str("\n\nKite's automatic scan found (a starting point; it only knows a few libraries):\n");
        out.push_str(&scan.join("\n"));
    }
    out.push_str(
        "\n\nMake it easy to read: 15–30 boxes; labels of 1–3 words (\"Org engine\", not a sentence) with the technology in `tech` (one short phrase); \
         one arrow per pair of boxes, its label combining verbs (\"reads + writes\"); no box with more than 8 arrows (merge similar targets, e.g. one \"SQLite files\" box); \
         4–6 groups. If diagram_put answers with `hints`, fix them and save again with `baseRevision`.",
    );
    out.push_str(&format!(
        "\n\nSave it with diagram_put, key `{key}`, a clear title, up to 60 boxes: name boxes the way the code does and put the technology in `tech` (\"Postgres\", \"axum\"). \
         When a box is one of the scanned parts above, set its `ref` to {{\"type\": \"mapNode\", \"id\": <the id in brackets>}}.\n\n\
         Read only: don't edit files, run builds, or start other work. Your final message is one sentence on what the map shows."
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_valid_document_keys() {
        assert_eq!(document_key(MapBuildKind::System, None).unwrap(), "system-design");
        assert_eq!(document_key(MapBuildKind::Service, Some("service:apps/Web")).unwrap(), "flow-service-apps-web");
        let long = "a".repeat(200);
        let key = document_key(MapBuildKind::Service, Some(&long)).unwrap();
        crate::documents::check_key(&key).unwrap();
        assert!(document_key(MapBuildKind::Service, Some("///")).is_err());
        assert!(document_key(MapBuildKind::Service, None).is_err());
    }

    #[test]
    fn the_request_names_the_key_and_stays_read_only() {
        let scan = vec!["- Zero260 (service, rust) [r#service:.]".to_string()];
        let text = request(MapBuildKind::System, "Zero260", "system-design", &scan, None);
        assert!(text.contains("key `system-design`"));
        assert!(text.contains("Read only"));
        assert!(text.contains("[r#service:.]"));
        assert!(text.contains("group"));
        assert!(text.contains("one arrow per pair") && text.contains("hints"));
        let flow = request(MapBuildKind::Service, "Zero260", "flow-api", &[], Some("API"));
        assert!(flow.contains("service API") && flow.contains("`function`"));
        assert!(!flow.contains("automatic scan"));
    }
}
