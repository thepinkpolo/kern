use kern_security::Redactor;

const NPM_TOKEN: &str = "npm_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8"; // npm_ + 36 alnum

#[test]
fn redacts_npm_access_token_with_kind() {
    let redactor = Redactor::new();
    let input = format!("registry token {NPM_TOKEN} end");
    let result = redactor.redact(&input);
    assert!(result.redacted);
    assert_eq!(result.text, "registry token [REDACTED:npm_token] end");
    let npm: Vec<_> = result
        .findings
        .iter()
        .filter(|finding| finding.kind == "npm_token")
        .collect();
    assert_eq!(npm.len(), 1);
    assert_eq!(npm[0].count, 1);
    assert!(!result.text.contains(NPM_TOKEN));
}

#[test]
fn npm_redaction_is_idempotent_and_aggregates() {
    let redactor = Redactor::new();
    let second = "npm_0123456789abcdefghijklmnopqrstuvwxyz";
    let input = format!("a {NPM_TOKEN} b {second} c");
    let first = redactor.redact(&input);
    assert_eq!(
        first.text,
        "a [REDACTED:npm_token] b [REDACTED:npm_token] c"
    );
    let finding = first
        .findings
        .iter()
        .find(|finding| finding.kind == "npm_token")
        .expect("npm_token finding");
    assert_eq!(finding.count, 2);

    let again = redactor.redact(&first.text);
    assert!(!again.redacted);
    assert!(again.findings.is_empty());
    assert_eq!(again.text, first.text);
}

#[test]
fn npm_token_requires_standalone_exact_length() {
    let redactor = Redactor::new();
    let short = format!("npm_{}", "a".repeat(35));
    let long = format!("npm_{}", "a".repeat(37));
    for value in [short, long, format!("x{NPM_TOKEN}")] {
        let result = redactor.redact(&value);
        assert!(
            !result.redacted,
            "unexpectedly redacted value: {value} -> {}",
            result.text
        );
    }
}
