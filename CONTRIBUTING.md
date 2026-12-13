# Contributing to SeamForge

Thanks for your interest in improving SeamForge! This document covers the development workflow, verification gates, and the conventions the repository enforces.

## Getting started

Prerequisites: **Node.js 22+**, **Rust 1.90+** (MSVC toolchain on Windows), and the platform audio/WebView dependencies described in [docs/CROSS_PLATFORM.md](docs/CROSS_PLATFORM.md).

```powershell
npm install
npm run tauri:dev        # run the desktop app with hot reload
```

## Verification gates

Every change must pass the same gates CI runs:

```powershell
npm run check            # typecheck + Vitest (DOM/unit) + cargo test --workspace + vite build
cargo fmt --all -- --check
cargo test -p seamforge_e2e --release --features live-seamforge   # live DSP & export E2E
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p seamforge_e2e --all-targets --features live-seamforge -- -D warnings
cargo clippy -p seamforge-wasm --target wasm32-unknown-unknown -- -D warnings
cargo audit              # run in CI security audit job
```

The live E2E suite generates synthetic multi-genre audio, runs the full analysis pipeline, and objectively audits rendered loops (continuity, sub-bass coherence, export metadata). Changes to DSP heuristics must keep it green.

## Conventions

### Commits
- Conventional commit style: `feat(scope): ...`, `fix(scope): ...`, `refactor(scope): ...`, `chore(release): ...`.
- Keep commits atomic — one logical change per commit.

### Rust
- `cargo fmt --all -- --check` and `clippy -D warnings` are hard gates; keep the workspace formatted and warning-free.
- Errors use the typed `AppError` variants (serialized as `{ kind, message }`); avoid `unwrap`/`expect` outside tests.
- Shared domain state lives in `crates/seamforge-core/src/session.rs` so desktop (`src-tauri`) and WebAssembly (`src-wasm`) obey identical invariants.
- The playback engine runs on a real-time `cpal` callback: no allocation, locking, or `Arc` drops there. Retired buffers go through the SPSC reclamation ring.
- Mutex poisoning is handled through `lock_or_recover` in `src-tauri/src/runtime.rs`.

### Frontend
- TypeScript strict mode; `npm run typecheck` must be clean.
- State lives in reducers/hooks (`useLoopSession`, `usePlaybackTransport`, `useStatusBanner`); async flows use `requestSeq` to drop stale results.
- Canvas interaction code prefers rect-aware math so it stays correct before layout measurements arrive.

### i18n
- All six locales (`en`, `ru`, `zh`, `ja`, `es`, `de`) must stay key-identical; `src/lib/i18n.test.ts` enforces key parity, rejects empty strings across all keys, and checks canonical analysis stage keys for localization.
- Keep UI labels human-friendly: avoid raw DSP jargon in user-facing surfaces.

### Rust ↔ TypeScript contract
- IPC DTOs and commands are mirrored in `src/api/types.ts` and `src/api/backend.ts`. The cross-file test `rust_and_typescript_ipc_contracts_stay_in_exact_lockstep` in `src-tauri/src/lib.rs` parses both TS files directly and fails loudly whenever Rust DTO fields, wire enum unions, or registered Tauri commands drift.

### Versions
Releases bump the version together across: `Cargo.toml` (`[workspace.package]` inherited by all four Rust crates), `Cargo.lock`, `package.json`, `package-lock.json`, `src-tauri/tauri.conf.json`, `CHANGELOG.md`, `README.md`, `docs/README.*.md`, and `docs/COMPARISON.md`. Releases are cut by pushing a `v*` tag; the release workflow verifies tag/version parity, builds all three OSes, and publishes GitHub Release assets.

## Documentation
- English documentation is canonical. `docs/README.*.md` are translations maintained best-effort; the English README and CHANGELOG take precedence when they diverge.
- Algorithm design, failure-mode analysis, and licensing provenance live in [docs/MIR_ARCHITECTURE.md](docs/MIR_ARCHITECTURE.md); read it before modifying DSP code.

## Reporting issues
- Use the issue templates. For security concerns, follow [SECURITY.md](SECURITY.md) instead of public issues.