//! Local plugins: install, enable/disable, per-company config and removal.

use org_core::plugins::{Contributions, PluginManifest, PluginPage, PluginSetting, PluginTool};
use org_core::{Actor, OrgError};
use org_store::orgs::NewOrg;
use org_store::OrgStore;
use serde_json::json;

fn board() -> Actor {
    Actor::Board("board".into())
}

fn manifest() -> PluginManifest {
    PluginManifest {
        name: "hello".into(),
        version: "1.0.0".into(),
        description: Some("A test plugin".into()),
        contributions: Contributions {
            settings: vec![PluginSetting {
                key: "api_key".into(),
                label: "API key".into(),
                kind: "secret".into(),
                required: true,
                help: None,
            }],
            tools: vec![PluginTool {
                name: "hello_world".into(),
                description: "Say hi".into(),
            }],
            pages: vec![PluginPage {
                key: "home".into(),
                title: "Hello".into(),
                file: "home.md".into(),
            }],
        },
    }
}

#[test]
fn plugins_install_configure_and_remove() {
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
    let p = s.save_plugin(&board(), "/tmp/hello", &manifest()).unwrap();
    assert!(!p.enabled);
    assert_eq!(s.plugins().unwrap().len(), 1);
    assert!(
        s.set_plugin_enabled(&Actor::Agent("a".into()), &p.id, true)
            .is_err(),
        "Board only"
    );
    let p = s.set_plugin_enabled(&board(), &p.id, true).unwrap();
    assert!(p.enabled);

    assert_eq!(s.plugin_config(&p.id, &org).unwrap(), json!({}));
    s.set_plugin_config(&board(), &p.id, &org, &json!({ "api_key": "x" }))
        .unwrap();
    assert_eq!(
        s.plugin_config(&p.id, &org).unwrap(),
        json!({ "api_key": "x" })
    );

    // Reinstall by name updates, not duplicates.
    let again = s.save_plugin(&board(), "/tmp/hello2", &manifest()).unwrap();
    assert_eq!(again.id, p.id);
    assert_eq!(s.plugins().unwrap().len(), 1);

    s.remove_plugin(&board(), &p.id).unwrap();
    assert!(s.plugins().unwrap().is_empty());
    assert!(matches!(s.plugin(&p.id), Err(OrgError::NotFound { .. })));
}
