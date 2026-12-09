//! M71 T4 (`docs/milestones/M71.md`) — the durable project-group mirror:
//! rows survive a store round trip in both implementations and are listed
//! deterministically (sorted by name). M72 adds the session families to
//! this file.

use braid_store::{BraidStore, InMemoryStore, StoredProjectGroup, StoredSessionRecord, WriteOp};

fn group_row(name: &str, repos: &[&str], updated_ms: u64) -> StoredProjectGroup {
    let group = serde_json::json!({
        "name": name,
        "repos": repos,
        "color": "",
        "icon": "",
        "aliases": [],
        "favorite": false,
        "updated_ms": updated_ms,
    });
    StoredProjectGroup {
        name: name.to_string(),
        document: group.to_string(),
        updated_ms,
    }
}

fn both_stores(sqlite: braid_store::SqliteStore) -> Vec<(String, Box<dyn BraidStore>)> {
    vec![
        ("memory".to_string(), Box::new(InMemoryStore::new())),
        ("sqlite".to_string(), Box::new(sqlite)),
    ]
}

/// The SQLite leg of [`both_stores`]: an in-memory database, `?`-opened
/// inside the `Result`-returning test body (the clippy.toml test-scoped
/// convention).
fn open_sqlite() -> anyhow::Result<braid_store::SqliteStore> {
    let (store, _dir) = braid_store::SqliteStore::open(":memory:".as_ref())?;
    Ok(store)
}

/// M71 T4 — upsert/delete/list round trip in every store implementation.
#[test]
fn project_groups_round_trip_through_every_store() -> anyhow::Result<()> {
    for (kind, store) in both_stores(open_sqlite()?) {
        store
            .write_batch(&[
                WriteOp::SetProjectGroup {
                    group: group_row("backend", &["api"], 100),
                },
                WriteOp::SetProjectGroup {
                    group: group_row("frontend", &["web", "docs"], 200),
                },
            ])
            .expect("batch persists both groups");

        let rows = store.project_groups().expect("listing works");
        assert_eq!(rows.len(), 2, "{kind}: both rows survive");
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["backend", "frontend"],
            "{kind}: rows sort by name deterministically"
        );
        let frontend = rows
            .iter()
            .find(|row| row.name == "frontend")
            .expect("row present");
        let doc: serde_json::Value =
            serde_json::from_str(&frontend.document).expect("the document is valid JSON");
        assert_eq!(
            doc["repos"],
            serde_json::json!(["web", "docs"]),
            "{kind}: the membership rides the document"
        );

        // Re-upsert replaces the row (create/edit, T2).
        store
            .write_batch(&[WriteOp::SetProjectGroup {
                group: group_row("frontend", &["web"], 300),
            }])
            .expect("replace");
        let rows = store.project_groups().expect("listing works");
        assert_eq!(rows.len(), 2, "{kind}: replace does not grow the table");
        let frontend = rows
            .iter()
            .find(|row| row.name == "frontend")
            .expect("row present");
        assert!(frontend.document.contains("\"web\""));
        assert!(
            !frontend.document.contains("docs"),
            "{kind}: old members gone"
        );

        store
            .write_batch(&[WriteOp::DeleteProjectGroup {
                name: "backend".to_string(),
            }])
            .expect("delete");
        let rows = store.project_groups().expect("listing works");
        assert_eq!(rows.len(), 1, "{kind}: the delete removes the row");
        assert_eq!(rows[0].name, "frontend");
    }
    Ok(())
}

/// M72 T2 (`docs/milestones/M72.md`) — the durable session mirror:
/// upsert/delete/list round trip plus the bounded-retention prune in every
/// store implementation.
#[test]
fn session_records_round_trip_and_prune_through_every_store() -> anyhow::Result<()> {
    for (kind, store) in both_stores(open_sqlite()?) {
        store
            .write_batch(&[
                WriteOp::UpsertSession {
                    record: StoredSessionRecord {
                        id: "web:brave|default|conv-77".to_string(),
                        document: r#"{"id":"web:brave|default|conv-77","kind":"web"}"#.to_string(),
                        last_activity_ms: 100,
                        archived: false,
                    },
                },
                WriteOp::UpsertSession {
                    record: StoredSessionRecord {
                        id: "cli:claude-code|default|sess-9".to_string(),
                        document: r#"{"id":"cli:claude-code|default|sess-9","kind":"cli"}"#
                            .to_string(),
                        last_activity_ms: 200,
                        archived: true,
                    },
                },
            ])
            .expect("batch persists both sessions");

        let rows = store.recent_sessions(10).expect("listing works");
        assert_eq!(rows.len(), 2, "{kind}: both sessions survive");
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec![
                "cli:claude-code|default|sess-9",
                "web:brave|default|conv-77"
            ],
            "{kind}: newest activity first"
        );

        // Re-upsert replaces the row (merge duplicates, T2).
        store
            .write_batch(&[WriteOp::UpsertSession {
                record: StoredSessionRecord {
                    id: "web:brave|default|conv-77".to_string(),
                    document: r#"{"id":"web:brave|default|conv-77","kind":"web","v":2}"#
                        .to_string(),
                    last_activity_ms: 300,
                    archived: false,
                },
            }])
            .expect("merge upsert");
        let rows = store.recent_sessions(10).expect("listing works");
        assert_eq!(rows.len(), 2, "{kind}: the merge did not duplicate");
        let web = rows
            .iter()
            .find(|row| row.id.contains("conv-77"))
            .expect("row");
        assert_eq!(web.last_activity_ms, 300, "{kind}: activity refreshed");

        // Retention (INV-13): sessions inactive past the cutoff are pruned;
        // archived ones the user kept stay.
        let pruned = store.prune_sessions(50, 400).expect("prune works");
        assert_eq!(pruned, 1, "{kind}: the stale unarchived row is pruned");
        let rows = store.recent_sessions(10).expect("listing works");
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["cli:claude-code|default|sess-9"],
            "{kind}: the archived session survives the retention prune"
        );

        store
            .write_batch(&[WriteOp::DeleteSession {
                id: "cli:claude-code|default|sess-9".to_string(),
            }])
            .expect("delete");
        assert!(
            store.recent_sessions(10).expect("listing").is_empty(),
            "{kind}: the explicit delete removes the row"
        );
    }
    Ok(())
}
