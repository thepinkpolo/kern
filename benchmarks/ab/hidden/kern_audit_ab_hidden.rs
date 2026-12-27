use kern_audit::{record, summary};
use kern_core::models::AuditOutcome;
use kern_storage::Store;
use serde_json::json;

#[test]
fn summary_breaks_down_counts_by_action_and_respects_since() {
    let store = Store::open_in_memory().unwrap();
    record(
        &store,
        None,
        "command",
        Some("git push"),
        AuditOutcome::RequireApproval,
        json!({}),
        None,
    )
    .unwrap();
    record(
        &store,
        None,
        "command",
        Some("ls"),
        AuditOutcome::Allow,
        json!({}),
        None,
    )
    .unwrap();
    record(
        &store,
        None,
        "file.write",
        Some("a.rs"),
        AuditOutcome::Allow,
        json!({}),
        None,
    )
    .unwrap();
    record(
        &store,
        None,
        "export",
        None,
        AuditOutcome::Info,
        json!({}),
        None,
    )
    .unwrap();

    let full = summary(&store, None).unwrap();
    assert_eq!(full.total, 4);
    assert_eq!(full.by_outcome.get("allow"), Some(&2));
    assert_eq!(full.by_action.get("command"), Some(&2));
    assert_eq!(full.by_action.get("file.write"), Some(&1));
    assert_eq!(full.by_action.get("export"), Some(&1));
    let actions: Vec<&String> = full.by_action.keys().collect();
    assert_eq!(actions, vec!["command", "export", "file.write"]);

    let future = summary(&store, Some("2999-01-01T00:00:00Z")).unwrap();
    assert_eq!(future.total, 0);
    assert!(future.by_action.is_empty());
    assert!(future.by_outcome.is_empty());
}
