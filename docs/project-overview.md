# RustyRAR: Ringkasan Arsitektur Project

Dokumen orientasi teknis untuk memahami susunan repository dan alur utama. Rangkuman ini dibuat dari inspeksi source, manifest, konfigurasi, README, dan telaah paralel. Referensi baris menunjuk ke source saat dokumen disusun.

## Gambaran singkat

RustyRAR adalah pengelola arsip dengan engine Rust bersama (`rustyrar-core`) dan tiga frontend: CLI, desktop Tauri/React, serta aplikasi desktop native berbasis eframe untuk Linux. Engine menyediakan deteksi format, list/create/extract/test/preview, progress/cancel/pause, serta sanitasi path. Sumber: `README.md:83-107`, `crates/rustyrar-core/src/lib.rs:1-21`.

## Peta repository

```text
Cargo.toml                         Workspace utama
crates/rustyrar-core/              Engine arsip dan keamanan
crates/rustyrar-cli/               CLI Clap, binary `rustyrar`
desktop/                           Frontend React + TypeScript + Vite
  src/                             App dan komponen UI
  src/lib/tauri.ts                 Bridge invoke/event Tauri
  src-tauri/                       Backend Tauri, command ke core
crates/rustyrar-native/            Desktop eframe/egui, workspace Cargo terpisah
scripts/                           NSIS installer dan Windows context-menu
.github/workflows/                 GitHub Actions
website/                           Website statis
 design-system/                    Token dan panduan desain
 docs/                             Dokumentasi project
```

Workspace root memasukkan `rustyrar-core`, `rustyrar-cli`, dan `desktop/src-tauri`, tetapi tidak memasukkan `rustyrar-native`; crate native mendeklarasikan workspace tersendiri. Sumber: `Cargo.toml:1-7`, `crates/rustyrar-native/Cargo.toml:1-3`.

## Engine bersama: `rustyrar-core`

API publik dideklarasikan di `crates/rustyrar-core/src/lib.rs:1-21`. `model.rs` mendefinisikan format, opsi kompresi/ekstraksi, metadata listing, ringkasan operasi, dan hasil preview (`model.rs:4-16, 47-59, 61-124, 126-233`).

`detect.rs` mengenali arsip dari magic bytes, lalu memakai ekstensi sebagai fallback; ia membedakan stream GZ/ZST dari TAR terkompresi (`detect.rs:7-16, 18-47, 50-106`). `ops.rs` menjadi facade yang meneruskan list, extract, create, test, dan preview ke adapter format (`ops.rs:12-26, 42-102, 104-203`). Adapter berada di `formats/` untuk ZIP, 7z, RAR, TAR, dan Zstd.

Alur umum:
1. Frontend memanggil API core secara langsung atau lewat backend-nya.
2. Core mendeteksi format dan memilih adapter.
3. Operasi menerima opsi/progress/cancel sesuai jenisnya.
4. Saat ekstraksi, path dinormalisasi dan divalidasi sebelum ditulis.

Core menyediakan format ZIP, 7Z, RAR, TAR, TAR.GZ, TAR.ZST, GZ, dan ZST (`model.rs:4-16`). Pembuatan RAR tidak didukung oleh API core; password untuk pembuatan hanya berlaku untuk ZIP dan 7z (`model.rs:47-58`, `ops.rs:104-163`).

### Keamanan dan operasi panjang

`security.rs` menolak NUL, traversal, path absolut/drive, nama device Windows, dan symlink yang keluar dari root ekstraksi (`security.rs:6-35, 38-110, 113-185`). Adapter TAR menolak symlink/hardlink (`formats/tar_fmt.rs:253-284`). `progress.rs` menyediakan `CancelToken`, pause/resume, snapshot progress, ETA, dan tracked I/O (`progress.rs:9-101, 159-297`).

Tes integrasi core meliputi round-trip, enkripsi, Zip-Slip, pause/resume, cancel, preview, dan format terkompresi (`crates/rustyrar-core/tests/archive_roundtrip.rs:25-319`). Tes tersebut tercantum; belum dijalankan dalam penyusunan dokumen ini.

## CLI

`crates/rustyrar-cli/src/main.rs` mendefinisikan subcommand `list`, `create`, `extract`, `test`, dan `preview` (sekitar baris 73-131), lalu memetakan opsi ke API `rustyrar-core` (baris 149-296). Bin bernama `rustyrar`; crate bergantung pada core lewat path dependency (`crates/rustyrar-cli/Cargo.toml:9-16`).

Perintah dasar yang didokumentasikan:

```sh
cargo build --release --locked -p rustyrar-cli
cargo test --locked -p rustyrar-core -p rustyrar-cli
```

Sumber: `README.md:120-143`. CLI menerima password sebagai argumen `--password`; hindari password sensitif di command line karena dapat tersimpan di shell history atau terlihat di process list.

## Desktop Tauri

Frontend berada di `desktop/src/`. `App.tsx` mengelola state dan orkestrasi, komponen seperti `ArchiveTable`, `Toolbar`, `Sidebar`, `PreviewPane`, `Dialogs`, dan `OperationCenter` menangani tampilan. `desktop/src/lib/tauri.ts` mengenkapsulasi invoke, event, dialog, drag, dan window API; tipe antarmuka ada di `desktop/src/types/archive.ts`.

Backend command ada di `desktop/src-tauri/src/lib.rs`. Command arsip meneruskan operasi ke core; beberapa operasi berjalan melalui `spawn_blocking`, lalu mengirim event progress/job selesai. Registrasi command ada dekat akhir file (`lib.rs:677-699`). Frontend menerima event `rustyrar://progress` dan `rustyrar://job-done` (`desktop/src/lib/tauri.ts:187-199`).

Build frontend yang didefinisikan package:

```sh
cd desktop
npm run dev
npm run build
npm run preview
```

`npm run build` menjalankan TypeScript compiler lalu Vite. `desktop/package.json` tidak mendefinisikan script test atau lint. Referensi: `desktop/package.json:11-15`; konfigurasi Tauri: `desktop/src-tauri/tauri.conf.json:6-28`.

## Desktop native Linux

`crates/rustyrar-native/` adalah aplikasi eframe/egui dengan binary `rustyrar-desktop`; ia bergantung langsung pada core dan punya workspace/lockfile mandiri (`crates/rustyrar-native/Cargo.toml:1-31`). `src/main.rs` mengatur mode UI normal, quick extract, dan quick create; ekstraksi/create/test dijalankan di thread latar dan menggunakan API core.

Build dan tes yang didokumentasikan:

```sh
cargo build --release --locked --manifest-path crates/rustyrar-native/Cargo.toml
cargo test --locked -p rustyrar-core -p rustyrar-cli
cargo test --release --locked --manifest-path crates/rustyrar-native/Cargo.toml --test linux -- --ignored
```

Sumber: `README.md:111-143`. Tes GUI Linux di-ignore secara default karena membutuhkan display (`crates/rustyrar-native/tests/linux.rs:1-43`). README mencatat kebutuhan toolchain C/C++, `pkg-config`, development files bzip2 dan xkbcommon; runtime memerlukan driver OpenGL dan xdg-desktop-portal dengan file chooser backend (`README.md:113-118`).

## Integrasi platform dan distribusi

`scripts/installer.nsi` mengatur installer Windows; `install-context-menu.ps1` dan `uninstall-context-menu.ps1` menangani integrasi context menu per-user. README menyebut menu Explorer dan updater sebagai fitur Windows (`README.md:36-37, 58-67`). Native Linux tidak menyediakan integrasi Explorer/updater installer Windows (`README.md:113-118`).

`.github/workflows/pages.yml` menerbitkan website statis dari `website/`. Workflow Linux terpisah di `.github/workflows/linux.yml` menjalankan tes workspace root dan native, tes GUI di Xvfb, build AlmaLinux 9, packaging RPM/AppImage, smoke test, serta upload artifact/checksum.

Packaging Linux berada di `packaging/linux/`: `rustyrar.spec` mendefinisikan paket RPM, `AppRun` memilih GUI atau CLI AppImage, dan `build-packages.sh` menyiapkan dua artifact beserta `SHA256SUMS.txt`. Versi paket Linux bersumber dari manifest workspace native. Workflow CI menggunakan appimagetool 1.9.1 dan static type2-runtime 20251108 dengan SHA-256 terverifikasi.

## Ketidaksesuaian metadata yang terverifikasi

Perlu diperiksa sebelum rilis atau perbaikan metadata:

- Versi workspace root `0.3.1`, sedangkan crate native `0.3.6`; CLI/core/Tauri mengikuti workspace root (`Cargo.toml:9-14`, `crates/rustyrar-native/Cargo.toml:3-9`).
- Nama installer NSIS default menggunakan `0.3.6`, sementara link unduhan README menyebut `0.3.1` (`scripts/installer.nsi:7-11`, `README.md:27-30`).
- `desktop/package.json` menyatakan `0.3.1`, sedangkan metadata root package di `desktop/package-lock.json` menyatakan `0.1.0` (`desktop/package.json:1-5`, `desktop/package-lock.json:1-9`).
- URL repository di `Cargo.toml` dan metadata desktop menunjuk ke halaman akun GitHub, bukan URL repo; README dan manifest native menunjuk ke repo `Rustyrar` (`Cargo.toml:14`, `desktop/package.json:6-10`, `crates/rustyrar-native/Cargo.toml:8-9`, `README.md:9-11`).
- File association Tauri mencantumkan `zst`, tetapi bukan `zstd` atau `tzst`; dialog pemilihan arsip menerima ekstensi tersebut (`desktop/src-tauri/tauri.conf.json:39-45`, `desktop/src/lib/tauri.ts:144-153`).

Temuan di atas hanya dicatat, tidak diperbaiki dalam tugas dokumentasi ini.

## Perintah pemeriksaan

Perintah proyek yang tercatat di README:

```sh
cargo test --locked -p rustyrar-core -p rustyrar-cli
cargo test --release --locked --manifest-path crates/rustyrar-native/Cargo.toml --test linux -- --ignored
```

Status saat telaah: pengecekan `cargo` gagal karena executable tidak tersedia di `PATH` (`cargo: command not found`); karena itu build/test Rust tidak terverifikasi. Frontend build juga tidak dijalankan.

## Area yang layak ditelaah sebelum perubahan

Ini observasi statis dari source, bukan laporan bug yang sudah direproduksi:

- Untuk 7z, level selain `Store` dihitung ke `_preset`, tetapi kode yang terlihat membuat konfigurasi LZMA2 tanpa meneruskan nilai itu (`crates/rustyrar-core/src/formats/sevenz_fmt.rs:75-80`). Verifikasi perilaku level kompresi dengan round-trip dan ukuran output sebelum mengubah.
- Jalur ekstrak RAR menerima satu entry penuh sebagai `Vec` sebelum menulis ke disk (`crates/rustyrar-core/src/formats/rar_fmt.rs:103-106`); preview RAR juga membaca seluruh entry sebelum membangun preview (`rar_fmt.rs:174-198`). Ini dapat memakai memori sebanding dengan ukuran entry.
- Backend Tauri menyimpan job dengan ID, sementara listener selesai pada `App.tsx` mengosongkan state job aktif tanpa mencocokkan `payload.jobId` (`desktop/src-tauri/src/lib.rs:33-45`, `desktop/src/App.tsx:262-283`). Periksa skenario dua job tumpang tindih untuk memastikan state UI tidak tertukar.

## Bukti dan batasan

Rujukan yang diberikan adalah file dan nomor baris yang diperiksa, bukan kontrak eksternal. Nomor baris bisa bergeser bila source berubah. Dokumen ini ringkasan orientasi, bukan audit keamanan penuh. Temuan di bagian area telaah belum diverifikasi lewat tes atau reproduksi. Build/test Rust gagal dijalankan karena `cargo` tidak tersedia di `PATH`; frontend build tidak dijalankan.
