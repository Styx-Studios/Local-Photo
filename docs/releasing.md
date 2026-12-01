# Releasing Local Photo

The release pipeline is [`.github/workflows/release.yml`](../.github/workflows/release.yml).
It runs on every push of a `v*` tag and publishes the tag's GitHub Release.

## Prepare and trigger a release

1. Merge the ready changes into `main`.
2. Bump the workspace version in `Cargo.toml` (`cargo xtask version set X.Y.Z`) and regenerate the
   `Cargo.lock` (`cargo update --workspace --offline`; never delete the lock).
3. Commit + push to `main`.
4. `git tag vX.Y.Z && git push origin vX.Y.Z` (one tag per push: more than 3 tags together do not
   generate a push event and the Release does not fire).
5. Check the jobs (`windows`, `linux`, `arch`) and the `publish` job. The release is created with
   `--generate-notes` and the assets are uploaded with `--clobber` (idempotent: running again on
   the same tag re-uploads the files).

**Bump before the tag, always**: the tag points to HEAD, and the assets carry the version name from
`Cargo.toml` (`localphoto-<ver>-*`). Tagging without a bump publishes assets with the old number.

An unpublished tag can be moved without ceremony (delete local + `git push origin :refs/tags/vX` +
re-tag on the good commit + push the tag alone); only an **already published** release requires deleting the release first.

## What the workflow builds

Only Windows, Linux and Arch (the same jobs as the suite's siblings). The `packaging/` scripts for
macOS, FreeBSD and Flatpak stay in the repo for manual use, but are not exercised in this fork's
CI.

- **Windows** (`packaging/windows/package.ps1`): per-machine MSI (WiX 5.0.2 + UI/Util extensions,
  own UpgradeCode) and the portable zip. Both go to `dist/release/`.
- **Linux** (`packaging/linux/package.sh --formats "appimage deb rpm tar"`, Ubuntu 22.04, glibc
  2.35+): `.AppImage` (+ `.zsync` when `zsyncmake` is present), `.deb` and `.rpm` (nfpm 2.48), and
  the `.tar.gz` with the FHS tree.
- **Arch**: the job downloads the `.tar.gz` from the `linux` job, stamps `pkgver`/`source`/`sha256sums` from
  the `Cargo.toml` (suite standard: the PKGBUILD never keeps an old version) and runs `makepkg` as
  the `builder` user; the asset comes out as `localphoto-<ver>-linux-x86_64.pkg.tar.zst`.
- **publish**: `SHA256SUMS.txt` + minisign signature of every asset with the
  `MINISIGN_KEY`/`MINISIGN_PASSPHRASE` secrets, self-verified against `packaging/minisign.pub`.
  **Transitional policy**: without secrets (or a key that does not match) the release goes out
  WITHOUT a signature, with a warning in the log — never with an invalid signature.

## Fonts (CJK)

The craft-fonts is vendored in `assets/craft-fonts` (rev `b076417`: BIZ UDPGothic, BIZ UDMincho,
Shippori Mincho, Noto Sans CJK SC, NanumGothic, Noto Sans Indic/Arabic/Symbols). The jobs pass
`CRAFT_FONTS_DIR=$GITHUB_WORKSPACE/assets/craft-fonts`; without it the build compiles but Chinese/Japanese
come out as tofu. When updating craft-fonts: swap the whole tree, bump
`assets/ATTRIBUTION.md` and run `CRAFT_FONTS_DIR=assets/craft-fonts cargo test -p localphoto-ui-egui i18n`
(the glyph coverage test). The `packaging/` scripts also accept `../craft-fonts` and an
external `CRAFT_FONTS_DIR`.

## Code signing

There is no Authenticode signing/notarization in this fork (suite decision: unsigned builds, the
GitHub checksum is the integrity anchor). If there ever is one: `packaging/windows/sign.ps1` and
`packaging/macos/import-cert.sh` read the certificate variables from the environment
(`WINDOWS_CERTIFICATE`/`WINDOWS_CERTIFICATE_PASSWORD`, `AZURE_*`, `APPLE_*`) and degrade to an
artifact without a signature when they are missing.

**Auto-update bootstrap:** an installation made with a release older than `craft-update`'s unsigned
policy needs to install, once, a release that already contains it; from then on the auto-update
flows.
