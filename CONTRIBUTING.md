# Contributing

## Development

Use Rust and Node versions declared by the project. Initialize new Rust
dependencies with `cargo add` and keep `Cargo.lock` committed.

Use `mise install` and `mise exec --` for the pinned build tools. After
editing `dist-workspace.toml`, run `mise exec -- dist generate-ci`, then
`mise exec -- dist generate-ci --check` and `mise exec -- actionlint`.
Inspect `mise exec -- dist plan --output-format=json` before tagging:
`ci.github.artifacts_matrix.include` must pair `aarch64-apple-darwin`
with `macos-26`. The release workflow reads the matrix at runtime.

Run the complete local checks before opening a pull request:

```bash
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo build --locked --all-targets
cargo test --locked --all-targets
pnpm --dir docs-site install --frozen-lockfile
pnpm --dir docs-site build
```

## Commits

Use Conventional Commits with English subjects, for example:

```text
feat: add Android emulator capture
fix: preserve spaces in typed text
docs: explain release downloads
```

## Releases

Releases follow the Acari workflow. Run `Prepare Release` from `main`, merge
the generated release PR, then push the resulting `vX.Y.Z` tag.
