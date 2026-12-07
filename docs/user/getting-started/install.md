---
title: Install Local Photo
description: Download Local Photo for Windows 11 or Linux, install it, and open your photo library.
order: 10
verified: 0.7.1
---

Download the file for your system from the [latest release](https://github.com/Styx-Studios/Local-Photo/releases/latest) and install it. In the file names, `<version>` stands for the version number, for example `0.7.1`.

## Windows 11

1. Open the [latest release](https://github.com/Styx-Studios/Local-Photo/releases/latest).
2. Download `localphoto-<version>-windows-x64.msi`. It fits most PCs (Intel and AMD, 64-bit).
3. Run the file. The installer asks where to install. The default is `C:\Program Files\Local Photo`, and upgrades stay in the folder you chose.
4. At the end, choose the option to start Local Photo.

Upgrading from an installer older than 0.6.0 also keeps Local Photo in the folder it was installed in. If that folder was deleted, the upgrade installs to `C:\Program Files\Local Photo`.

To run it without installing, download `localphoto-<version>-windows-x64-portable.zip`.

## Linux

The release has these files for `x86_64`.

| File                                         | Notes                                                    |
|----------------------------------------------|----------------------------------------------------------|
| `localphoto-<version>-linux-x86_64.AppImage` | Runs anywhere.                                           |
| `localphoto-<version>-linux-x86_64.deb`      | For Debian and Ubuntu.                                   |
| `localphoto-<version>-linux-x86_64.rpm`      | For Fedora, RHEL and openSUSE.                           |
| `localphoto-<version>-linux-x86_64.tar.gz`   | Unpack anywhere.                                         |
| `localphoto-<version>-linux-x86_64.pkg.tar.zst` | For Arch Linux. Install with `pacman -U <file>`.      |

On a Wayland desktop, Local Photo runs through XWayland when it is available, because only X11 gives it file drag-and-drop.

## First run

1. Start Local Photo. It opens your library at `~/Pictures/Local Photo Library`. A new library starts with demo photos.
2. To bring in your own photos, see [Import photos](../guides/import-photos.md).

## Still stuck?

Open an issue in the [issue tracker](https://github.com/Styx-Studios/Local-Photo/issues).
