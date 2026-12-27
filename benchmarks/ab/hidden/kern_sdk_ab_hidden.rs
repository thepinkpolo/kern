use kern_sdk::{parse_manifest, validate_manifest};

fn manifest_with_hooks(hooks: &str) -> String {
    format!(
        "schema_version = \"1\"\n\
         id = \"acme-lint\"\n\
         name = \"Acme Linter\"\n\
         version = \"1.2.3\"\n\
         description = \"Checks style conventions.\"\n\
         hooks = [{hooks}]\n"
    )
}

#[test]
fn duplicate_hook_names_are_rejected() {
    for hooks in [
        r#""post-index", "post-index""#,
        r#""post-index", " post-index ""#,
        r#""Post-Index", "post-index""#,
        r#""pre-export", " a ", "A""#,
    ] {
        assert!(
            parse_manifest(&manifest_with_hooks(hooks)).is_err(),
            "expected duplicate hooks to be rejected: {hooks}"
        );
    }

    let mut manifest = parse_manifest(&manifest_with_hooks(r#""post-index""#)).unwrap();
    manifest.hooks = vec!["post-index".into(), " POST-INDEX ".into()];
    assert!(
        validate_manifest(&manifest).is_err(),
        "validate_manifest must reject duplicates too"
    );
}

#[test]
fn distinct_hook_names_still_validate() {
    assert!(parse_manifest(&manifest_with_hooks(r#""post-index", "pre-export""#)).is_ok());
    assert!(parse_manifest(&manifest_with_hooks("")).is_ok());
    assert!(parse_manifest(&manifest_with_hooks(r#""post-index", "post_export""#)).is_ok());
    assert!(parse_manifest(&manifest_with_hooks(r#""ok", "  ""#)).is_err());
}
