# Repository Guidelines

## Project Structure

Kitepost is a local-first API client. Put shared behavior such as HTTP execution, scripting, workspace storage, and secret redaction in `crates/kitepost-core/`. Both the CLI in `crates/kitepost-cli/` and the Tauri desktop service in `src-tauri/src/` use this crate.

React components live in `src/components/`. Access Tauri commands through the `Backend` interface in `src/backend.ts` so tests can substitute `src/test/memoryBackend.ts`. Desktop icons live in `src-tauri/icons/`.

## Build and Development

Use Node.js 24 and stable Rust to match CI. Install the platform dependencies listed in `README.md`, then run these commands from the repository root.

- `npm ci` installs dependencies from the lockfile.
- `npx tauri dev` starts Vite and launches the desktop app.
- `npm run build` checks TypeScript and builds the frontend into `dist/`.
- `cargo build --release -p kitepost-cli --locked` builds the CLI.
- `npx tauri build --no-bundle -- --locked` verifies the desktop build without creating an installer.

## Coding Style and Naming

Use two spaces, double quotes, and semicolons in TypeScript. Keep strict type checks enabled. Use PascalCase for components and their filenames (`RequestEditor.tsx`) and camelCase for functions and variables.

Use four spaces in Rust, snake_case for modules and functions, and PascalCase for types. Check formatting with `cargo fmt --all -- --check`.

## Testing

- `npm test` runs Vitest in jsdom. Write React Testing Library tests in `src/__tests__/` using `*.test.ts` or `*.test.tsx`. Reuse fixtures from `src/test/`.
- `cargo test --workspace --locked` runs Rust unit and integration tests. Place integration tests in the relevant crate’s `tests/` directory, following names like `io_roundtrip.rs`.
- `node scripts/acceptance.mjs` exercises the CLI against the local server and fixtures in `examples/acceptance/`.

CI sets no coverage percentage. Add regression tests for fixes. Use synthetic secrets when checking redaction in history and reports.

## Commits and Pull Requests

Most commits use `feat:` or `fix:` followed by a concise Chinese summary, such as `fix: 修复脚本运行结果中的敏感值脱敏`.

Describe the behavior change, link related issues, and list the checks you ran. Include screenshots for visible UI changes. Review CI results on Windows, macOS, and Linux.
