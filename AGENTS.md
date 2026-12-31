# Agent Notes for 900Slides

This repository uses the exact lint, typecheck, and test commands from the project scaffolding. Run them in this order:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run check --prefix apps/desktop
npm run tauri:dev --prefix apps/desktop
```

- No telemetry, analytics, or remote calls are permitted in the application code.
- The workspace contains only the 11 library crates under `crates/`.
- The Tauri v2 desktop app lives in `apps/desktop/` and is built separately from the workspace.

At the end of every sprint, follow the [sprint closeout steps](CONTRIBUTING.md#sprint-closeout).
Update GitHub through a reviewed pull request for that sprint. Check the exact
title and description for privacy before posting or editing. Verify CI, the
merge and the resulting default branch before reporting completion.

## Project wiki

When the local, Git-ignored `wiki/` exists, keep it current and private.
Record the outcome, verification status, PR, merged revision and open work.

- At session start, read only `wiki/NOW.md`, `wiki/RULES.md`, and `wiki/INDEX.md` from `wiki/`.
- Search the wiki before answering from memory or changing a project file.
- Before editing a project file outside `wiki/`, search `wiki/pages/lessons.md` for its path.
- Verify changing state in the system that owns it before acting on it.
- Read `wiki/SCHEMA.md` before adding, correcting, splitting, or checking entries.
- Immediately log every decision and each request that changes the goal, limits, or open work.
- After a state change, update `wiki/NOW.md` first and any affected pages before handing back.
- Run `python3 wiki/lint.py` and fix its errors before handing back after a state change.
