## Summary

<!-- What problem does this change solve and how? Keep it focused. -->

## Verification

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace --all-targets`
- [ ] Docs build (`cd docs && npm ci && npm run docs:build`) if docs changed

## Honesty & compatibility checklist

- [ ] No capability, compatibility, performance or token-saving claim is
      unverified; harness claims cite official docs and update `checked_on`.
- [ ] No placeholder implementation is presented as complete.
- [ ] `kernel init` still does not modify application source or harness configs.
- [ ] New stored content respects provenance, redaction and the
      critical-only-from-trusted invariant.
- [ ] Destructive operations remain previewable and explicitly confirmed.
- [ ] Docs and `docs/backlog.md` are updated when behaviour changes.
