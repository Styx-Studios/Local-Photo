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
token and an unknown option stop either program with exit code 2, the app before its window, and so does a value the CLI
can't read; an option is named without its value, which may be a mistyped token (`control_args::unknown_option`). In the code:
- `LOCALPHOTO_CONTROL_TOKEN` leaves the environment before anything else of each `main` but, in the app, the answer to
  the OpenGL probe. That covers the programs the
  library crates start (`engine`, `gpu`, `ui-egui`); the ones `apps/localphoto` starts also go through
  `control_server::command`, which removes the variable again.
- The token file goes when `main` drops the channel (`control_server::Control`). Code that ends the process elsewhere
  while the window runs closes it first (`control_server::Handle`). Nothing in the app crate uses `eprintln!` once the
  channel is open: it panics on a closed standard error; use `log`.
- A connection is served through the `ControlStream` the gate hands over (`control_server::serve_connection`), never a
  copy of its socket: on Windows a copy is inheritable, and a program the app opens would hold the connection after the
  app closes.
- Both binaries read `args_os`: `std::env::args` panics on an argument that isn't text, printing what may be a token.
- Tests keep every token in a `TestTokenDir`, and run the window binary only where it stops before the window
  (`app()` in `apps/localphoto/tests/it/control_channel.rs`; the CLI's is `program()` in its `tests/it/main.rs`).

**Debt**: the flags
`--automation-read-root`/`--automation-write-root` do not exist in this app yet. Docs: `docs/mcp.md`.

## Tests never reach the user's computer
`cargo test` must not read, write or show anything of the person at the keyboard.
- What does (the updater, the settings, model and pictures folders, the cards) is born off, and only the two `main`s turn
  it on: `localphoto_engine::host::connect` and, in the app, `LocalPhotoApp::connect_updater`. A new service that reaches
  the computer goes the same way, and into `crates/ui-egui/src/system_tests.rs`, which reads the sources and fails when
  a test could reach one.
- A test's files go in `localphoto_testkit::scratch(name)`: a folder of its own on every call, removed at the end.

## Starting the window: ours, with the suite's OpenGL probe
`main` answers the OpenGL probe (`craft_platform::graphics::answer_opengl_probe`) as its first statement: the probe is
this program started again, and it must do nothing else.

The other Local apps open the window with `craft_platform::graphics::Launch`. Here `window_gpu.rs` does it, on purpose,
because `Launch` would lose: a probe that builds egui's own pipeline on each adapter, since there are drivers that list,
open a device and fail there; the renderer that failed or crashed being left out at the next start; the app starting
itself again with the next renderer, channel included, when the window fails after the probe; Vulkan; and
`LOCALPHOTO_GPU_BACKEND`. HDR is no reason: `hdr_display.rs` only reports SDR today.

OpenGL is the last of the chain and is loaded in the app itself, without the probe's other process, which has no public
call for an app with its own start: ask for one in `local-libs` instead of copying it. Two things stand in for it: the
renderer is marked before its driver is touched, so a crash there leaves it for last next time; and the processor
(Direct3D 12's WARP) comes first, which also means that a card with OpenGL and no Direct3D 12 is not used.

One start that dies proves nothing against a renderer (the computer went down, somebody stopped it). The marker is
locked by its process, so a window still opening is never taken for a failure. After one failure the window opens with
the next renderer, which is not remembered, and the start after that tries the first again; two failures in a row of
that same one put it back for good, and the crash of one that stood in for it is not the second. A card that always
crashes costs two starts with its first choice and one with each stand-in that crashes too. After that the starts open
with the one that worked, unless one of them is stopped before its window: the next goes through those that crash once
more. Keep both halves of the rule.

A start that never gets to a renderer, as over SSH or in a text console, is no failure of one: nothing is noted, no other
is tried, and the error is said as it is (`window_gpu::after_failure`). A renderer forced with `LOCALPHOTO_GPU_BACKEND`
or `WGPU_BACKEND` that opens the window is always remembered.

No failure to start ends in silence. `startup_failure.rs` says it on standard error and in the log and, on Windows, where
nobody reads standard error and no program drives the app, in a message box; `graphics.log` says what was tried.
`--control` or `--control-token` on the command line and `LOCALPHOTO_NO_PREFS` count as a program, a port from
`LOCALPHOTO_CONTROL_PORT` alone doesn't.

## What closing keeps
- **An update** (`crates/ui-egui/src/closing.rs`, `holds_open_work`) waits while there is a task in the activity stack
  (import, export, merge, denoise, downloads; not the face scan, which goes on at the next start), XMP sidecars to write,
  an adjustment, a button held, text being typed, changes the disk refused, a dialog, a file dialog, a question or notice,
  a slideshow, or input queued by the control channel. Tasks, sidecars and an adjustment that show no progress for 10
  minutes stop counting (a program may begin an adjustment and never end it); everything else is on the screen for the person to end.
- **After an update** the app comes back with `--memory` or with the library open then, if it was started with one. The
  control channel and the files to import do not come back (`docs/control-protocol.md`).
- **Under the update's card**, or any modal, no key acts on the photos; the strip in the corner, of an update that
  downloads or waits, is no modal and stops none. A question of the app sends the card away first
  (`updates_ui::step_aside`), and no card comes up over one: it waits for the answer (`updates_ui::tick`).
- **Closing the window** saves the text of an open Info, mask name or import settings field, asks about tasks and about
  changes the disk refused, and loses a face name or a keyword typed without Return and what is in a dialog.
- **The end of the Windows session** (`App::on_session_end`) saves those same fields, ends the adjustment being dragged as
  an undo step, writes the queued changes, the view and the preferences with the window's place, and last the
  XMP sidecars, none of which begins later than 1.5 s after the notice (a file nobody looked at yet is asked about, for
  as long as that). It asks nothing, and does it at each of the two notices (Windows gives about 5 s in
  all). It loses what closing loses, tasks under way, a brush stroke or a drag on the photo not let go, and the sidecars
  not written: the catalog has their data, but they are only written at the next edit or by Save Metadata.

## Text fields
The text belongs to the item where the edit began, never to what is shown or selected when the field is left
(`tests_field_owner.rs`). Undo starts afresh by itself in a field that gains the focus with another text; one that keeps
the focus while its item changes calls `TextEditState::clear_undoer`, and a button that writes into a field calls
`TextEditState::record_edit`.

Photos, albums and faces are numbered per library. Opening another one saves the open fields first, then forgets whatever
goes by a number: in the engine as it opens the library (`open_stores`), in the interface in `forget_the_last_library`
(`panels/settings.rs`). The XMP sidecars that wait are written wherever their file is known to be there; a file nobody
knows of yet is waited for up to a second, and what is left is told. When the other library doesn't open, the first one
is opened again with what no file of it says (`Session::left_behind`). A new field that holds such a number goes in one
of the two, and background work that ends on photos by number carries its library, or keeps the library from being
switched as a merge does.

A row that comes or goes moves the ones under it, and a photo dropped on a folder moves its file there. What a worker
thread finds out about files changes the sidebar only while no button is down (`rows_held` in `panels/left.rs`), and is
compared with the catalog as it is by then. The catalog itself is not held: an import or Synchronize adds folders whenever
it gets to them. The guard is in the drop (`folder_steady_in`): a folder that came where it is less than 0.3 s ago takes no
photo, and the person is told. Scrolling the sidebar doesn't count, and a quick drop on folders that stood still is taken.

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
no `unsafe` outside `crates/sysmem` and the `remove_var` block at the top of each binary's `main`, no `unwrap`/`panic!` in production code,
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
