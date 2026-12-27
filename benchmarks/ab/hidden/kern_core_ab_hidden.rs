use kern_core::config::{CheckGate, ProjectConfig};

fn config_with_gates(names: &[&str]) -> ProjectConfig {
    let mut config = ProjectConfig::default();
    config.checks.gates = names
        .iter()
        .map(|name| CheckGate {
            name: (*name).to_string(),
            command: "true".to_string(),
        })
        .collect();
    config
}

#[test]
fn duplicate_gate_names_are_case_insensitive() {
    for names in [
        &["fmt", "FMT"][..],
        &["Fmt", "fmt"][..],
        &[" test ", "Test"][..],
        &["clippy", "CLIPPY"][..],
    ] {
        assert!(
            config_with_gates(names).validate().is_err(),
            "expected case-insensitive duplicate to be rejected: {names:?}"
        );
    }
}

#[test]
fn distinct_gate_names_still_validate() {
    assert!(config_with_gates(&["fmt", "clippy", "test"])
        .validate()
        .is_ok());
    assert!(config_with_gates(&["check:unit", "check:e2e"])
        .validate()
        .is_ok());
}
