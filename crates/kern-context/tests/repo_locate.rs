//! Integration test over this repository's own scanned sources.

use std::path::PathBuf;

use kern_context::locate_code;
use kern_core::config::ProjectConfig;
use kern_core::paths::ProjectPaths;
use kern_project::{extract_symbols, scan_project};
use kern_storage::Symbol;

fn repo_symbols() -> Vec<Symbol> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root");
    let project = ProjectPaths::new(&root);
    let config = ProjectConfig::default();
    let scan = scan_project(&project, &config).expect("scan repository");
    let mut symbols = Vec::new();
    for file in &scan.files {
        symbols.extend(extract_symbols(
            &file.path,
            file.language.as_deref(),
            &file.content,
        ));
    }
    symbols
}

#[test]
fn realistic_prompts_hit_the_expected_file_and_chatter_returns_nothing() {
    let symbols = repo_symbols();
    assert!(
        symbols.len() > 500,
        "expected a substantial symbol index, got {}",
        symbols.len()
    );

    let prompts = [
        (
            "where is the code that extracts symbols from source files",
            "crates/kern-project/src/symbols.rs",
        ),
        (
            "how does refresh_inner update derived knowledge for changed files",
            "crates/kern-project/src/init.rs",
        ),
        (
            "list symbols stored per path",
            "crates/kern-storage/src/symbols.rs",
        ),
        (
            "where are the cli args for locate defined",
            "crates/kern-cli/src/args.rs",
        ),
        (
            "how is a context pack built within a token budget",
            "crates/kern-context/src/lib.rs",
        ),
        (
            "how are recovery packs assembled for a session",
            "crates/kern-context/src/lib.rs",
        ),
        ("sensitive path check", "crates/kern-security/src/lib.rs"),
        (
            "evaluate a proposed action against policy rules",
            "crates/kern-policy/src/lib.rs",
        ),
        (
            "generate markdown exports for knowledge",
            "crates/kern-project/src/export.rs",
        ),
        (
            "doctor diagnostics severity report",
            "crates/kern-doctor/src/lib.rs",
        ),
        (
            "serve the mcp server over stdio",
            "crates/kern-mcp/src/lib.rs",
        ),
        (
            "how are checkpoint file snapshots captured",
            "crates/kern-project/src/checkpoint.rs",
        ),
        (
            "acquire a cooperative file lock with expiry",
            "crates/kern-coordination/src/lib.rs",
        ),
        (
            "detect repeated command failure signatures",
            "crates/kern-storage/src/failures.rs",
        ),
        (
            "record measured token usage for session",
            "crates/kern-storage/src/usage.rs",
        ),
        (
            "resolve project paths and database location",
            "crates/kern-core/src/paths.rs",
        ),
        (
            "load global config from toml",
            "crates/kern-core/src/config.rs",
        ),
        ("project config validate", "crates/kern-core/src/config.rs"),
        (
            "Store::open read only database diagnostics",
            "crates/kern-storage/src/lib.rs",
        ),
        (
            "locate code hints for prompt",
            "crates/kern-context/src/locate.rs",
        ),
    ];

    let mut hits = 0usize;
    let mut wrong = 0usize;
    for (prompt, expected) in prompts {
        let hints = locate_code(&symbols, prompt, 5);
        let paths: Vec<&str> = hints.iter().map(|hint| hint.path.as_str()).collect();
        let hit = paths.contains(&expected);
        if hit {
            hits += 1;
        } else if !paths.is_empty() {
            wrong += 1;
        }
        println!(
            "{} | prompt={prompt:?} expected={expected} got={:?}",
            if hit { "HIT " } else { "MISS" },
            paths
        );
    }
    println!("hit rate: {hits}/{}", prompts.len());

    let chatter = [
        "merhaba",
        "hello",
        "continue",
        "devam et",
        "commit and push",
        "what do you think?",
        "teşekkürler",
        "good morning",
        "fix the code",
        "add tests",
    ];
    for prompt in chatter {
        let hints = locate_code(&symbols, prompt, 5);
        assert!(
            hints.is_empty(),
            "chatter prompt {prompt:?} returned {:?}",
            hints
                .iter()
                .map(|hint| (&hint.path, &hint.name))
                .collect::<Vec<_>>()
        );
    }

    // Silence is acceptable; pointing somewhere wrong is not.
    assert!(wrong <= 1, "{wrong} prompts were misdirected");
    assert!(hits >= 10, "hit rate too low: {hits}/{}", prompts.len());
}
