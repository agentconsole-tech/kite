//! Managed Agent profiles: one per company key, pinned Agent version and
//! Environment, with a qualification attestation.

use org_core::managed_agents::{ManagedAgentProfile, QUALIFIED_MODEL};
use org_core::{Actor, Money, OrgError};
use org_store::orgs::NewOrg;
use org_store::OrgStore;
use serde_json::json;

fn board() -> Actor {
    Actor::Board("board".into())
}

fn profile(org: &str) -> ManagedAgentProfile {
    ManagedAgentProfile {
        id: String::new(),
        org_id: org.into(),
        profile_key: "managed".into(),
        display_name: "Managed Claude".into(),
        anthropic_agent_id: "agent-1".into(),
        agent_version: "3".into(),
        environment_id: "env-1".into(),
        model: QUALIFIED_MODEL.into(),
        max_session_cost: Money(1_000_000),
        api_key_secret: "secret-1".into(),
        enabled: true,
        retention_acknowledged: true,
        qualification: json!({ "betaVersion": "managed-agents-2026-04-01" }),
        qualified_at: Some("2026-11-08T00:00:00Z".into()),
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn profiles_are_upserted_by_key_and_board_only() {
    let s = OrgStore::open_in_memory().unwrap();
    let org = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let p = s
        .save_managed_agent_profile(&board(), &profile(&org))
        .unwrap();
    assert_eq!(s.managed_agent_profiles(&org).unwrap().len(), 1);
    assert_eq!(s.managed_agent_profile(&org, "managed").unwrap().id, p.id);
    let mut again = profile(&org);
    again.display_name = "Renamed".into();
    let p2 = s.save_managed_agent_profile(&board(), &again).unwrap();
    assert_eq!(p2.id, p.id, "same profile key updates");
    assert_eq!(p2.display_name, "Renamed");
    assert!(matches!(
        s.save_managed_agent_profile(&Actor::Agent("a".into()), &profile(&org)),
        Err(OrgError::Forbidden { .. })
    ));
}
