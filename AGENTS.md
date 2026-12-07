# Project Notes

## Verification

- Root TypeScript tests: `npm test`
- Root TypeScript typecheck: `npm run typecheck`
- Desktop frontend build/typecheck: `npm --prefix desktop run build`
- Rust tests: `cd desktop/src-tauri && cargo test --lib`
- Rust compile check: `cd desktop/src-tauri && cargo check --all-targets`

`cargo fmt --check` currently reports broad pre-existing formatting drift across the Rust tree; avoid whole-file reformatting when making scoped changes.

## Language

- All code, comments, docs, commit messages and PR text are in **English**.
- Russian lives only in the app's user-facing translations (locale files and translated UI strings).

## Comments

- Default to no comment. Rely on good naming.
- Write a comment only when it explains something the code cannot: why a non-obvious decision was made, an invariant, a protocol quirk, a measured constraint.
- Never narrate what the code does line by line, never restate the signature, never leave edit history ("now we do X instead of Y") — that is what git is for.

## Commits

- Conventional Commits in English: `type(scope): summary` — e.g. `fix(external): cache key canonicalization`.
- Types: `feat`, `fix`, `refactor`, `test`, `docs`, `chore`, `perf`.
- Summary in imperative mood, lowercase, no trailing period; details in the body after a blank line.
- One logical change per commit.
