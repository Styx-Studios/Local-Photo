# AGENTS.md — Local Photo

Independent fork of lightcraft (ArtCraft), rebranded for João's Local suite.
Pure Rust + egui. No account, no telemetry, no dependency on third-party servers.
Photo library + non-destructive RAW development; Lightroom is the behaviour reference.

## How work reaches `main` (common to every Local app)

This repository is one of the Local apps. The suite-wide rules live in the maintainer's private
`dev-notes` repository (`AGENTS.md`, `MEMORY.md`, `docs/git-protocol.md`, `docs/planos/padrao-craft.md`).
**If you are an agent and that repository is not on this machine, stop and ask the maintainer before
changing anything:** the rules below are the summary, not the whole.

- **Never in the main checkout.** Work in a worktree `<root>/worktree-claude/<repo>-<topic>` on a
  branch `claude/<topic>`, created from an up-to-date `origin/main`; push the branch. The main
  checkout stays clean on `main`. Nothing is committed directly to `main`.
- **Commits:** in Portuguese, one intent per commit, no `Co-Authored-By`. Everything published in the
  repository (README, ROADMAP, docs, code comments, this file) is in English.
- **Local gate before every push:** `cargo xtask ci` (format, clippy with `-D warnings`, build, unit
  and kittest tests, the app's own checks, `cargo deny`, the `local-libs` mirror check). Never
  `cargo fmt --all`: it reformats the vendored code in `libs/`. Changed `packaging/`? The gate still
  runs: tests read the `.wxs`, `.desktop` and metainfo files.
- **Release only through `release.sh`** (`Styx-Studios-Crates/scripts/release.sh <app> <branch> <X.Y.Z>`
  in `dev-notes`): it merges the green branch, bumps the version, waits for CI on `main` and pushes
  the tag; GitHub Actions builds and publishes. Never create a tag or a release by hand. Changes that
  do not alter the binary (docs, this file, README, workflows, `deny.toml`) need no release: open a
  pull request from the `claude/<topic>` branch, wait for green CI and merge it; no version bump, no tag.
- **Delivery standard** for code and UI:
  - a clean-context review of each unit before the next one;
  - a test that fails without the change for every bug, and a test for every new function;
    `cargo test` never reads or writes the user's real settings, files or AI connections;
  - UI: a visual pass in light and dark, at the window's minimum width and at about 1100 px, using
    mouse **and** keyboard;
  - accessibility: every new or touched control has a name, the right role and works from the
    keyboard (visible focus, Tab order, Enter/Space, Esc), with an automatic kittest check on the
    AccessKit tree;
  - docs that the change made false (README, ROADMAP, this file) fixed in the same change.
- **Dependencies:** every added, removed or updated dependency needs the committed `Cargo.lock` and a
  line in the suite's dependency inventory (kept in a private repository of the organization). No git dependencies.
- **Shared code** (`craft-update`, `craft-mcp`, `craft-ai-ui`, `craft-icons`, `craft-palette` under
  `libs/craft-libs/crates/`, the fonts under `assets/craft-fonts/`, and `libs/local-ai/` where the app
  has it): these are mirrors of `Styx-Studios/local-libs` and `Styx-Studios/local-ai`. Change them at
  the source and sync; `scripts/check-mirror.sh` fails otherwise.
- **Secrets:** never read, copy or print keys, keystores, passphrases or `.env` files.

## Rules
- **No git sources:** no dependency may point to `git+` (CI checks this; applies to the root
  `Cargo.lock` and to the one in `libs/craft-libs`). Everything comes from crates.io (pinned by the lock) or from
  `libs/` (vendored).
- **Downloads at run time:** a model or data file the app fetches by itself comes only from an asset
  of this repository's own releases, built from the one constant `RELEASES` in
  `crates/fetch/src/assets.rs`, with its size and SHA-256 pinned in the code, and only on the user's
  request. No third-party address, no fallback to one. What is mirrored and why: `docs/downloads.md`.
- **Disk:** on the maintainer's workstation the `target/` policy of `dev-notes` (`MEMORY.md` §4) applies; elsewhere, `cargo clean` when done.

## Structure
- `crates/` — engine and modules (`localphoto-*`), in layers L0–L6 (`cargo xtask layers`)
- `apps/localphoto` — desktop app + control channel; `apps/localphoto-cli` — CLI/MCP
- `libs/` — vendored forks: `craft-libs` (base 1e6f1278; `crates/update` comes from `local-libs`),
  `egui` 079906a, `winit` 3fd7ae6, `winprint.rs` 417ac3c, `rustls-rustcrypto`
- `assets/craft-fonts/` — the whole of craft-fonts, vendored (build input `CRAFT_FONTS_DIR`)
- `packaging/` — Windows (WiX/MSI), Linux (AppImage/deb/rpm/tar), Arch (PKGBUILD), macOS, FreeBSD
- `docs/` — architecture, formats, RAW coverage (`raw-parity.md`), user manual (`docs/user/`)
- `xtask/` — build/CI tasks (`cargo xtask ci`, `layers`, `assets`)
- `scripts/check-mirror.sh` — checks the crates and assets (`craft-fonts`) mirrored from `local-libs` against the source (CI and `xtask ci`)

## Agent-native (MCP)
`crates/mcp` (stdio server + headless/`Remote` over the loopback control channel) and
`localphoto-cli mcp` (headless or `--connect [ADDR]`). The suite's shared crate is
**`craft-mcp`** (source `local-libs`, mirror in `libs/craft-libs/crates/mcp`), used by `--connect`
(bare port = loopback; public host refused) and by the app's control channel (`craft_mcp::control_auth`: the
handshake, the token and the accept loop). `run --script` accepts JSON Lines or an array of
steps; `commands --search TEXT` filters the catalogue.

The first line of every connection to `127.0.0.1:PORT` (`localphoto --control PORT`) is
`{"id":0,"method":"auth","params":{"token":"…"}}`, with the token of the file the app names in its log
(`docs/control-protocol.md`, Authentication); `localphoto-cli … --connect` does it by itself. A taken port, an unusable
token and an unknown `--…` option stop the app before its window. In the code:
- `LOCALPHOTO_CONTROL_TOKEN` leaves the environment in the first statement of each `main`. That covers the programs the
  library crates start (`engine`, `gpu`, `ui-egui`); the ones `apps/localphoto` starts also go through
  `control_server::command`, which removes the variable again.
- The token file goes when `main` drops the channel (`control_server::Control`). Code that ends the process elsewhere
  while the window runs closes it first (`control_server::Handle`). Nothing in the app crate uses `eprintln!` once the
  channel is open: it panics on a closed standard error; use `log`.
- A connection is served from the stream the gate accepted, never from a `try_clone` of it
  (`control_server::serve_connection`): on Windows a copy is inheritable, and a program the app opens would hold the
  connection after the app closes.
- Both binaries read `args_os`: `std::env::args` panics on an argument that isn't text, printing what may be a token.
- Tests keep every token in a `TestTokenDir`, and run the window binary only where it stops before the window.

**Debt**: the flags
`--automation-read-root`/`--automation-write-root` do not exist in this app yet. Docs: `docs/mcp.md`.

## Build
```
cargo build --locked          # debug
cargo test --locked           # the vendored sources are always used (.cargo/config.toml), same as CI
cargo xtask ci                # full gate (fmt, clippy, tests, layers, assets, cargo-deny, local-libs mirrors)
packaging/windows/package.ps1 # MSI + portable (Windows)
packaging/linux/package.sh    # AppImage/deb/rpm/tar (Linux)
```

CJK fonts: the craft-fonts vendored in `assets/craft-fonts` is the build input
(`CRAFT_FONTS_DIR=assets/craft-fonts cargo run -p localphoto`). Without it everything builds and runs, but
Chinese/Japanese have no glyphs; releases always build with it.

Technical code rules (never-crash, layers, everything is a command, tests):
no `unsafe` outside `crates/sysmem` and the one `remove_var` at the top of each binary's `main`, no `unwrap`/`panic!` in production code,
every input (file, command, MCP, preferences) is hostile until proven otherwise.

## Upstream and the `C:\Dev\storytold` folder

Mentions of `storytold/*` in code, comments, docs and attributions (NOTICE/ATTRIBUTION) are
historical reference and a license obligation. **Nothing** is read from `C:\Dev\storytold` in build, test
or release: everything comes from the repo itself (crates.io pinned by the lock + vendored `libs/`/`assets/craft-fonts`).
That folder exists only as a local reference for the `sync-upstream` skill.

## Assets: icons, images, fonts
- No proprietary product assets (Adobe and the like). Only own work, public domain/CC0,
  CC-BY with attribution, OFL or permissive (MIT/Apache).
- Every asset has a line in `assets/ATTRIBUTION.md` in the same commit (`cargo xtask assets` checks;
  `libs/` is a vendored tree and carries its original attribution).
- Fonts other than the embedded Inter live in craft-fonts (vendored in `assets/craft-fonts`).
