//! Backups and database health (feature `instance-operations/backup`,
//! `diagnostics`): a copy taken from a live file database, checked read-only,
//! never written over an existing file.

use org_core::Actor;
use org_store::backup::{
    backup_all, backup_sqlite_file, databases_under, storage_usage, verify_backup,
    verify_sqlite_file,
};
use org_store::orgs::NewOrg;
use org_store::OrgStore;

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kite-backup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_backup_is_a_checked_copy_that_never_overwrites() {
    let dir = scratch("copy");
    let s = OrgStore::open(&dir.join("org.sqlite3")).unwrap();
    s.create_org(
        &Actor::Board("board".into()),
        NewOrg {
            name: "Acme".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let health = s.db_health(s.now()).unwrap();
    assert_eq!(health.integrity, "ok");
    assert_eq!(health.schema_version, health.latest_version);
    assert_eq!(
        (health.orgs, health.live_runs, health.stuck_runs),
        (1, 0, 0)
    );

    let dest = dir.join("backups/org.sqlite3");
    assert!(s.backup_to(&dest).unwrap() > 0);
    assert!(s.backup_to(&dest).is_err(), "never overwrites");
    let check = verify_backup(&dest).unwrap();
    assert!(check.restorable, "{check:?}");
    assert_eq!(check.schema_version, Some(health.latest_version));
    assert!(check.counts.contains(&("orgs".to_string(), 1)));

    // Opening the copy as a store works and is separate from the live one.
    let copy = OrgStore::open(&dest).unwrap();
    s.create_org(
        &Actor::Board("board".into()),
        NewOrg {
            name: "Later".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(copy.orgs().unwrap().len(), 1);

    // Any SQLite file: copied from a read-only connection.
    let other = dir.join("brain.sqlite3");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE notes (t TEXT); INSERT INTO notes VALUES ('hi');")
        .unwrap();
    backup_sqlite_file(&other, &dir.join("backups/brain.sqlite3")).unwrap();
    assert!(
        verify_sqlite_file(&dir.join("backups/brain.sqlite3"))
            .unwrap()
            .restorable
    );

    std::fs::write(dir.join("junk.sqlite3"), "not a database").unwrap();
    assert!(!verify_sqlite_file(&dir.join("junk.sqlite3"))
        .map(|c| c.restorable)
        .unwrap_or(false));

    let usage = storage_usage(&dir);
    assert!(usage
        .iter()
        .any(|i| i.name == "backups" && i.is_dir && i.bytes > 0));
    assert!(
        usage.windows(2).all(|w| w[0].bytes >= w[1].bytes),
        "biggest first"
    );
}

#[test]
fn backup_all_copies_every_database_into_a_new_folder_outside_the_data_folder() {
    let root = scratch("all");
    let data = root.join("data");
    let s = OrgStore::open(&data.join("org/org.sqlite3")).unwrap();
    s.create_org(
        &Actor::Board("board".into()),
        NewOrg {
            name: "Acme".into(),
            ..Default::default()
        },
    )
    .unwrap();
    rusqlite::Connection::open(data.join("agent.sqlite3"))
        .unwrap()
        .execute_batch("CREATE TABLE chats (id TEXT)")
        .unwrap();
    std::fs::create_dir_all(data.join("org/workspaces/repo")).unwrap();
    rusqlite::Connection::open(data.join("org/workspaces/repo/app.db"))
        .unwrap()
        .execute_batch("CREATE TABLE x (y)")
        .unwrap();
    let found = databases_under(&data);
    assert!(found.contains(&"org/org.sqlite3".into()) && found.contains(&"agent.sqlite3".into()));
    assert!(
        !found.iter().any(|p| p.starts_with("org/workspaces")),
        "checkouts aren't Kite's data"
    );

    assert!(
        backup_all(
            &s,
            std::path::Path::new("org/org.sqlite3"),
            &data,
            &data.join("backups"),
            "x"
        )
        .is_err(),
        "not inside the data folder"
    );
    let report = backup_all(
        &s,
        std::path::Path::new("org/org.sqlite3"),
        &data,
        &root.join("out"),
        "20261107-120000",
    )
    .unwrap();
    assert!(report.ok, "{report:?}");
    assert_eq!(report.files.len(), 2);
    assert!(report.folder.ends_with("kite-backup-20261107-120000"));
    assert!(root
        .join("out/kite-backup-20261107-120000/org/org.sqlite3")
        .is_file());
    assert!(
        backup_all(
            &s,
            std::path::Path::new("org/org.sqlite3"),
            &data,
            &root.join("out"),
            "20261107-120000"
        )
        .is_err(),
        "same folder twice"
    );
}
