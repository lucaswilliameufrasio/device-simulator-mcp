# Device Simulator MCP

- Keep the MCP server framework-agnostic.
- Keep device I/O in platform-specific helpers and presentation in the MCP tool layer.
- Use `cargo add` for Rust dependencies and keep `Cargo.lock` committed.
- Use pnpm 12.30.1 and Node.js 26.15.1 or newer for `docs-site`.
- Keep code, comments, and tests in English.
- Do not use shell interpolation for user-provided tool arguments.
- Run Rust checks and `pnpm --dir docs-site build` before handoff.
- Keep release installers and device flows validated before publishing changes.

## Business rules

- **Find the existing rule first:** before creating a function, validation or calculation that implements a business rule, load the `lean-implementation` skill (`lucaswilliameufrasio/agent-skills`). Do not load it for routine edits (text, renames, an isolated test).
