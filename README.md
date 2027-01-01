<p align="center"><img src=".github/assets/logo.png" width="104" alt="RustyRAR logo"></p>

<h1 align="center">RustyRAR</h1>

<p align="center"><b>A fast archive manager for Windows and Linux. RAR archives are extract-only: RustyRAR cannot create .rar files.</b><br>
Written in Rust. <a href="#linux">Build the native Linux app</a>.</p>

<p align="center">
  <a href="https://github.com/Sujalx77/Rustyrar/releases/latest"><img src="https://img.shields.io/github/v/release/Sujalx77/Rustyrar?label=version&color=c2410c" alt="Latest release"></a>
  <a href="https://github.com/Sujalx77/Rustyrar/releases"><img src="https://img.shields.io/github/downloads/Sujalx77/Rustyrar/total?label=downloads&color=c2410c" alt="Total downloads"></a>
  <a href="https://github.com/Sujalx77/Rustyrar/stargazers"><img src="https://img.shields.io/github/stars/Sujalx77/Rustyrar?style=flat&label=stars&color=c2410c" alt="GitHub stars"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-c2410c" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/Rust-Tauri%20v2-c2410c" alt="Built with Rust and Tauri v2">
  <img src="https://img.shields.io/badge/license-MIT-c2410c" alt="MIT license">
</p>

<p align="center">
  <img src=".github/assets/hero.png" alt="RustyRAR browsing a ZIP archive with compression ratios, archive scope filters, and action toolbar">
</p>

<div align="center">

### Download

| | Windows x64 | macOS (Universal) |
| --- | --- | --- |
| **Installer (Recommended)** | [RustyRAR-windows-x64-setup.exe](https://github.com/Sujalx77/Rustyrar/releases/latest/download/RustyRAR-windows-x64-setup.exe) | [RustyRAR-macos-universal.dmg](https://github.com/Sujalx77/Rustyrar/releases/latest/download/RustyRAR-macos-universal.dmg) |

[All releases](https://github.com/Sujalx77/Rustyrar/releases) · [SHA-256 checksums](https://github.com/Sujalx77/Rustyrar/releases/latest/download/SHA256SUMS.txt)

</div>

> [!IMPORTANT]
> RustyRAR is published only here on [GitHub Releases](https://github.com/Sujalx77/Rustyrar/releases). The installer runs per-user without requiring administrator privileges, adds Start Menu shortcuts, registers **"Open with RustyRAR"** in Windows Explorer, and supports **in-app one-click updates**.

<table align="center">
  <tr>
    <td align="center" width="25%"><h3>8+</h3>archive formats<br><sub>ZIP, RAR, 7Z, TAR, GZ, ZST</sub></td>
    <td align="center" width="25%"><h3>1 MB</h3>buffered ZIP I/O<br><sub>+ Rayon &amp; multi-threaded Zstd</sub></td>
    <td align="center" width="25%"><h3>AES-256</h3>encrypted archives<br><sub>create &amp; extract safely</sub></td>
    <td align="center" width="25%"><h3>0</h3>ads, popups, or telemetry<br><sub>free and open source</sub></td>
  </tr>
</table>

## Standalone Extraction Box

Right-click any archive in Windows Explorer and choose **Extract Here**, **Extract to Folder**, or **Compress with RustyRAR** to launch a compact, WinRAR-style progress box without opening the full window — complete with **Elapsed time**, **Time left (ETA)**, live **Speed**, **Background**, **Pause / Resume**, and **Cancel**.

<p align="center">
  <img src=".github/assets/extract-box.png" width="44%" alt="RustyRAR standalone compact extraction progress window">
  &nbsp;&nbsp;
  <img src=".github/assets/extract-done.png" width="44%" alt="RustyRAR standalone extraction completed window">
</p>

## Why RustyRAR

- **Clean, non-freezing UI.** Compression, extraction, previews, and integrity checks run off the UI thread with instant **Pause / Resume** and cooperative **Cancel**.
- **Built-in one-click updates.** RustyRAR checks GitHub Releases silently on startup, notifies you in the title bar when a new version is available, and updates itself in-place from **Settings -> Updates**.
- **Supported archives only.** The disk browser hides unrelated files (images, videos, etc.) so folders stay focused on archives you can open and extract.
- **Quick Look preview.** Inspect text, source code, images, or binary hex dumps right inside an archive before extracting.
- **Drag and drop both ways.** Drop archives to open them, drop files/folders to compress them, or drag selected archive entries straight out to Windows Explorer.
- **Zip-Slip protection.** Every extracted path is strictly sanitized against `..`, drive letters, UNC paths, NUL bytes, Windows reserved device names, and escaping symlinks.
- **Native Windows shell integration.** Reversible per-user (HKCU) right-click menu entries (**Open with RustyRAR**, **Extract Here**, **Extract to Folder**, **Compress with RustyRAR**) plus registration inside Windows' native **Open with...** dialog.

## Supported Formats

| Format | Browse & Preview | Extract | Create | AES-256 Encryption |
| --- | :---: | :---: | :---: | :---: |
| `.zip` | Yes | Yes | Yes | Create & Extract |
| `.7z` | Yes | Yes | Yes | Create & Extract |
| `.rar` | Yes | Yes | Extract-only* | Extract |
| `.tar` | Yes | Yes | Yes | - |
| `.tar.gz` / `.tgz` | Yes | Yes | Yes | - |
| `.tar.zst` / `.tzst` | Yes | Yes | Yes | - |
| `.gz` | Yes | Yes | Yes | - |
| `.zst` | Yes | Yes | Yes | - |

<sub>*RAR creation uses a proprietary format; RustyRAR cannot create .rar files and uses the bundled UnRAR library (C/C++) to extract them. Use `.7z` or `.zip` when creating archives.</sub>

## Files That Can Be Left

RustyRAR writes a new archive beside its final place and moves it there when it is complete. After an error or a cancel the unfinished file is removed. If RustyRAR or the computer stops in the middle, a hidden file with a name like **`.rustyrar-….tmp`** can stay in the folder of the archive. Its size can be that of the whole archive, and RustyRAR never removes it later.

Look inside before you delete such a file. It can hold the only copy of an older archive of yours that was being replaced.

## Desktop vs CLI

Both executables share the same Rust engine (`rustyrar-core`):

- **`rustyrar-desktop.exe`** — Visual desktop explorer, preview pane, drag-and-drop, standalone extraction box, themes (Light / Dark / Soft Gray), and built-in updater.
- **`rustyrar.exe`** — Fast terminal CLI for scripts and automation (no extra runtime when built with the MSVC toolchain; GNU-toolchain builds need `libwinpthread-1.dll`, which the installer bundles).

```powershell
rustyrar.exe list bundle.zip
rustyrar.exe create backup.zip .\folder --level maximum --password "secret"
rustyrar.exe extract bundle.7z --to-folder
rustyrar.exe extract bundle.rar --here
rustyrar.exe test bundle.zip
rustyrar.exe list old.zip --encoding shift-jis
rustyrar.exe utf8-names old.zip new.zip
```

## Workspace Layout

```text
crates/rustyrar-core   Standalone Rust archive, encryption & security engine
crates/rustyrar-cli    Standalone command-line tool (rustyrar.exe)
desktop/               Tauri v2 + React + TypeScript + Tailwind + shadcn/ui + GSAP GUI
scripts/               NSIS Windows installer & HKCU context menu scripts
design-system/         Color, spacing, and typography tokens
docs/                  Brand guidelines
```

## Building from Source

### Linux

The native desktop app uses eframe on Wayland or X11. It has its own Cargo
workspace. Build it from the repository root with stable Rust, a C/C++ toolchain,
pkg-config and the development files for bzip2 and xkbcommon. At runtime use
an OpenGL driver and xdg-desktop-portal with a file chooser backend (e.g.
xdg-desktop-portal-kde on Plasma). Windows Explorer integration and the Windows
installer updater are unavailable on Linux.

### RPM and AppImage packages

The Linux GitHub Actions workflow builds x86_64 RPM and AppImage artifacts
against AlmaLinux 9 (glibc 2.34 baseline). Download the artifacts from a
successful **Linux CI & Packaging** workflow run. RPM users can install with
`sudo dnf install ./rustyrar-<version>-1.x86_64.rpm`.

For AppImage, verify checksums, mark the file executable, then launch it:

```sh
sha256sum -c SHA256SUMS.txt
chmod +x ./RustyRAR-<version>-x86_64.AppImage
./RustyRAR-<version>-x86_64.AppImage
```

The AppImage bundles a static Type 2 runtime and does not require system
`libfuse.so.2`. If user-space mounting is restricted, run it with
`--appimage-extract-and-run`. OpenGL and `xdg-desktop-portal` with a file
chooser backend remain runtime prerequisites.

The workflow also publishes `rustyrar` CLI binary alongside the desktop app in
both packages. Use the AppImage CLI with `--cli`, for example:

```sh
./RustyRAR-<version>-x86_64.AppImage --cli --help
```

To build binaries from source, use the commands below.

```sh
cargo build --release --locked --manifest-path crates/rustyrar-native/Cargo.toml
cargo build --release --locked -p rustyrar-cli
crates/rustyrar-native/target/release/rustyrar-desktop
```

For optional desktop integration, ensure `~/.local/bin` is on your desktop
session's PATH. These commands add a launcher and an **Open With** entry.

```sh
install -Dm755 crates/rustyrar-native/target/release/rustyrar-desktop ~/.local/bin/rustyrar-desktop
install -Dm755 target/release/rustyrar ~/.local/bin/rustyrar
install -Dm644 desktop/src-tauri/icons/128x128.png ~/.local/share/icons/hicolor/128x128/apps/dev.rustyrar.app.png
install -Dm644 scripts/dev.rustyrar.app.desktop ~/.local/share/applications/dev.rustyrar.app.desktop
update-desktop-database ~/.local/share/applications
```

Run the core tests and, in a graphical session, the native ZIP round-trip test.
The latter opens and closes two progress windows.

```sh
cargo test --locked -p rustyrar-core -p rustyrar-cli
cargo test --release --locked --manifest-path crates/rustyrar-native/Cargo.toml --test linux -- --ignored
```

### Windows (Tauri)

Requires Windows 10/11, Rust (stable), Node.js, and optionally NSIS 3.x for the installer:

```powershell
cd desktop
npm install
npm run build
cd ..
cargo test --workspace
cargo build --release -p rustyrar-cli -p rustyrar-desktop -p rustyrar-shell
makensis scripts\installer.nsi
```

Keep `rustyrar_shell.dll` beside `rustyrar-desktop.exe` for the dynamic
Extract to Folder menu label. The installer registers the DLL when the
Explorer context menu component is selected.

Builds made with the GNU toolchain (`x86_64-pc-windows-gnu`) may need
`libwinpthread-1.dll`. The installer script detects this and bundles the DLL.
Copy it from the `bin` folder of the MinGW toolchain you built with to
`target\release` first, or pass its full path:

```powershell
makensis "/DWINPTHREAD_DLL=C:\msys64\ucrt64\bin\libwinpthread-1.dll" scripts\installer.nsi
```

## Star History

<a href="https://www.star-history.com/?repos=sujalx77%2Frustyrar&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=sujalx77/rustyrar&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=sujalx77/rustyrar&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=sujalx77/rustyrar&type=date&legend=top-left" />
 </picture>
</a>

## Privacy

RustyRAR runs 100% offline with zero accounts, analytics, or telemetry. It connects online only to check `github.com/Sujalx77/Rustyrar/releases/latest` for updates (and to download the official installer when you click **Update now**).

## Acknowledgements

UI structure, spacing rhythm, and surface tokens are inspired by [Arke](https://github.com/Koimsurai/Arke). Built with Rust, Tauri v2, React, Tailwind CSS, shadcn/ui, GSAP, `zip`, `flate2`, `tar`, `sevenz-rust2`, `zstd`, `unrar`, and `rayon`.

## Author & License

- **Author:** [Sujalx7](https://github.com/Sujalx77)
- **License:** MIT
