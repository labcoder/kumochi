# Kumochi

A local-first desktop AI presence: a NativeShell shell (`kumochi.exe`) and a headless brain (`kumochid.exe`). Windows first. How it works inside: `docs/development/architecture.md`.

## Commands
- Build: `cargo build --workspace` (the toolchain is pinned in `rust-toolchain.toml`)
- Test: `cargo test --workspace`. Tests never touch the network. The one exception: a test may bind `127.0.0.1:0` and talk to that socket. No other address, port, host name or DNS.
- Lint: `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`
- Licenses, advisories, duplicates: `cargo deny check`
- Dev tasks: `cargo xtask help`
- CI (`.github/workflows/ci.yml`, Windows) runs fmt, clippy and tests; all must pass. Details: `CONTRIBUTING.md`.

## Layout
Every crate and folder: `CONTRIBUTING.md`. `shell-core` and `render` name no UI framework, `session` does no I/O, dev tasks are Rust in `xtask` with no scripts in other languages, and every user-facing string lives in `locales/en/` and `locales/es/`. A change to an English string changes its Spanish in the same pull request.

## Code rules
- Names that change with the product live only in `crates/protocol/src/constants.rs`. Debug builds use the "Dev" names, so they never touch an installed Kumochi.
- `unsafe` only in a crate's `platform` module, one operation per block, each with `// SAFETY:`.
- No `unwrap()` outside tests. `thiserror` between modules; `anyhow` only in `xtask`.
- tokio runs in the brain only. Kumochi's shell code never uses it; a UI framework's own internal runtime is allowed. The shell's UI thread never blocks.
- Workspace lints live in `Cargo.toml`; silence one with `#[expect(..., reason = "...")]`.
- NativeShell is pinned to a git revision in `Cargo.toml`; upgrading it is its own change.
- A module's `docs/development/` page changes in the same pull request as the module.
- A hot-path change (rendering, the pipe, stream parsing, audio) carries a before-and-after measurement from the reference machine.
- Wire: keep the control bootstrap readable for mismatch diagnosis and tags append-only by default;
  review a change to a recorded payload, its fields or nested tags, for old readers. More: `CONTRIBUTING.md`.

## Fixing a bug
- Start with a test that fails on the old code, at the lowest layer that shows the bug.
- Name the owner of the broken rule, grep its callers, and fix it there once. A guard at the
  symptom needs a reason in the PR and a `shortcut:` comment. More: `CONTRIBUTING.md`.

## Tests and harnesses
- Use what exists first: a unit test beside the code, a recorded fixture, the brain's `test_support`, the
  link fixture. A new harness or xtask task names who keeps using it and what no existing check can show.
- `#[ignore]` states what the test needs and the command that runs it.

## Commits
- Conventional Commits for commits and PR titles, `type(scope): summary`; types and style in `CONTRIBUTING.md`. PRs are squash-merged under their title.
- Commits are the owner's: no AI attribution, no `Co-authored-by` or "Generated with" lines.

## Rules that protect users
- No telemetry. Network calls are limited to the accounts the user sets up, model downloads they
  authorize, a daily update check and download the user can switch off, and a link preview the
  user asks for by clicking "Load preview" on that link: it
  contacts that site, may follow checked redirects to other public http(s) addresses, extracts
  only the page's Open Graph title and description as text, and requests no image, favicon or
  other subresource. During those HTTPS handshakes, including setup, Windows and macOS may fetch
  missing chain certificates and trust lists. macOS may also fetch certificate status.
  An OS trust evaluation admitted before refusal
  or cancellation can still make those lookups; Kumochi sends no credentials or application data to them.
- Secrets live only in Windows Credential Manager or the macOS Keychain: never in logs, command
  lines, files or the environment. Hold them in `Secret`, which prints `***`.
- A fresh profile's random ChatGPT host ID is not an authentication credential. It lives in the
  profile's SQLite authority and stays redacted; this does not move any secret out of the vault.
- The one exception: Claude Code's own files that hold its sign-in (such as `.credentials.json`, `.claude.json` and its profile store) may exist only inside Kumochi's Claude Code folder, readable by the user and SYSTEM only.
  Kumochi never reads, copies or relays their contents; it opens handles only to check metadata and permissions, and to delete.
  Disconnect and erase remove them with the folder, without provider logout, since the folder alone doesn't prove session custody. Nothing else is exempt.
- On the Mac, Claude Code keeps Kumochi's sign-in in the login keychain, under names made from
  Kumochi's Claude Code folder, and it runs with the person's real home folder to reach that
  keychain. Kumochi may check whether those exact entries exist. Disconnect and erase delete them.
  Kumochi also deletes the log folders Claude Code makes for Kumochi's questions in the person's
  Library/Caches. Kumochi never reads the secret, never touches any other entry, and deletes
  nothing when it can't tell which entry is its own.
- Never log prompts, transcripts, screen text, images or tool arguments.
- Screenshots go only to the model the user chose.
- Use only the connections the user sets up inside Kumochi. Never read, copy or depend on credentials, tokens, sessions or config that other apps or the developer's machine hold (Claude Code, Codex, gh, browsers and the like).
- Clean room: nothing from HeyClicky's code, protocol, schemas, prompts, assets or identifiers.
- Kumochi is `PolyForm-Noncommercial-1.0.0`: source-available, never called open source. No one
  else's GPL, LGPL or AGPL code ships in it: new dependencies must pass `deny.toml`'s license list.
