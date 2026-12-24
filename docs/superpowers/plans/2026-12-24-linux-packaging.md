# Paket Linux RustyRAR Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** AppImage dan RPM x86_64 yang dibuat GitHub Actions, dengan izin file, symlink, nama file, dan `.tar.xz`/`.tar.bz2` yang benar di Linux.

**Architecture:** Perbaikan ada di `rustyrar-core`, di balik `cfg(unix)`: satu helper untuk membuat file dengan mode, satu modul untuk link yang dibuat setelah semua file selesai. Packaging berupa script di `packaging/linux/` yang dipanggil `linux.yml`. Rilis hanya terjadi setelah paketnya sendiri lulus uji di sistem bersih.

**Tech Stack:** Rust 2024, `tar` 0.4, `zip` 9.10, `sevenz-rust` 0.6, `lzma-rust2` 0.26, `bzip2` 0.6, `rpmbuild`, `appimagetool`, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-24-linux-packaging-design.md`

## Global Constraints

- Rust tidak dipasang di laptop. Semua compile dan test berjalan di GitHub Actions.
- Perilaku Windows tidak berubah, kecuali format baru dan profil release.
- Proteksi Zip-Slip tidak melemah. Test lama yang boleh diubah hanya `rejects_zip_slip_variants` (Task 2).
- Batas bawah: x86_64, glibc 2.34. Build di container `almalinux:9`.
- `bzip2-devel` tidak pernah dipasang di container build.
- `appimagetool` 1.9.1, SHA256 `ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0`.
- `type2-runtime` 20251108, SHA256 `2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d`.
- Tag rilis `v<versi rustyrar-native>-linux.<N>`, contoh `v0.3.7-linux.1`.
- Commit core dipisah dari commit packaging.
- File berisi `sudo` ditulis dengan `write_file`/`patch`, bukan terminal. Sebelum commit: `grep -rn '__hermes_sudo\|SUDO_ASKPASS' .github packaging` harus kosong.
- Selalu pakai `-R RigenEdnu/Rustyrar` pada `gh`, karena remote `upstream` juga ada.

## Siklus CI

"Push dan tunggu CI" pada setiap task berarti:

```bash
git push origin HEAD:RigenEdnu/build-linux; sleep 15
id=$(gh run list -R RigenEdnu/Rustyrar --commit "$(git rev-parse HEAD)" --workflow test.yml --limit 1 --json databaseId --jq '.[0].databaseId')
gh run watch "$id" -R RigenEdnu/Rustyrar --exit-status || gh run view "$id" -R RigenEdnu/Rustyrar --log-failed
```

Untuk langkah "harus gagal", cukup job core. Kegagalannya harus berasal dari assertion yang disebut, bukan dari error compile.

## Review Focus

1. **Tarball dari GitHub** memuat entri `pax_global_header`. Entri itu tidak boleh menjadi file atau muncul di daftar. (Task 4)
2. **Ekstrak ulang ke folder yang sama**, dengan file read-only dan symlink dari ekstraksi sebelumnya: berhasil dan isinya diperbarui. (Task 4)
3. **Folder tujuan berada di balik symlink**, misalnya `~/Downloads` yang dipindah ke disk lain: link tetap dibuat. (Task 4)
4. **Arsip ZIP dan 7z berpassword yang memuat symlink**: round-trip benar. (Task 5)
5. **`.tar.xz` terpotong** karena unduhan putus: error, bukan sukses. (Task 6)

## Struktur File

| File | Tanggung jawab |
|---|---|
| `crates/rustyrar-core/src/fsutil.rs` (baru) | Membuat file hasil ekstrak dengan mode yang benar |
| `crates/rustyrar-core/src/links.rs` (baru, `cfg(unix)`) | Aturan target symlink dan pembuatan link |
| `crates/rustyrar-core/tests/unix_fidelity.rs` (baru) | Test mode, link, dan file khusus |
| `crates/rustyrar-core/tests/tar_xz_bz2.rs` (baru) | Test format baru di semua OS |
| `packaging/linux/` (baru) | Script paket, spec RPM, lisensi UnRAR, uji asap |
| `.github/workflows/linux.yml` (baru) | Build, uji asap, rilis |

---

### Task 1: Test core di Windows dan pembersihan `test.yml`

**Files:** Modify: `.github/workflows/test.yml`

**Interfaces:** Produces: workflow yang bisa dipanggil dengan `uses: ./.github/workflows/test.yml`.

- [ ] **Step 1:** Ubah pemicu menjadi `push: branches: ["**"]`, `workflow_dispatch`, dan `workflow_call`.
- [ ] **Step 2:** Beri job `core` matrix `os: [ubuntu-latest, windows-latest]`, `fail-fast: false`, nama `Core and CLI (${{ matrix.os }})`.
- [ ] **Step 3:** Ganti dua baris `SUDO_ASKPASS=... sudo ... apt-get` menjadi `sudo apt-get update` dan `sudo apt-get install -y <paket yang sama>`.
- [ ] **Step 4:** Jalankan `grep` sisa wrapper dari Global Constraints. Expected: kosong.
- [ ] **Step 5:** Commit `ci: run core tests on Windows and clean up apt commands`. Push dan tunggu CI. Expected: semua job lulus. Jika test core gagal di Windows, itu kegagalan lama: berhenti dan laporkan.

---

### Task 2: Nama perangkat Windows

**Files:** Modify: `crates/rustyrar-core/src/security.rs`

- [ ] **Step 1: Ubah test.** Hapus `"dir/CON.txt"` dan `"nul"` dari `rejects_zip_slip_variants`, lalu tambahkan:

```rust
#[test]
fn reserved_device_names_are_rejected_only_on_windows() {
    let dir = TempDir::new().unwrap();
    for name in ["dir/CON.txt", "nul", "src/aux.c"] {
        let res = sanitize_extract_path(dir.path(), name);
        assert_eq!(res.is_err(), cfg!(windows), "{name}");
    }
}
```

- [ ] **Step 2:** Commit, push, tunggu CI. Expected: test baru gagal di Ubuntu, lulus di Windows.
- [ ] **Step 3:** Di `sanitize_extract_path`, syaratnya menjadi `cfg!(windows) && is_windows_reserved_name(segment)`. Perbarui komentar dokumentasinya.
- [ ] **Step 4:** Commit `fix(core): allow Windows device names on other systems`. Push dan tunggu CI. Expected: lulus.

---

### Task 3: Izin file

**Files:**
- Create: `crates/rustyrar-core/src/fsutil.rs`, `crates/rustyrar-core/tests/unix_fidelity.rs`
- Modify: `lib.rs`, `formats/mod.rs`, `formats/{tar,zip,sevenz,rar}_fmt.rs`

**Interfaces:** Produces:
- `pub(crate) fn create_output_file(target: &Path, mode: Option<u32>) -> io::Result<File>`
- Field baru `InputItem::mode: Option<u32>`, yaitu `st_mode` lengkap di Unix dan `None` di OS lain.
- Di `sevenz_fmt.rs`: `fn unix_mode(entry: &SevenZArchiveEntry) -> Option<u32>`, bernilai `windows_attributes >> 16` jika atribut ada dan bit `0x8000` aktif.
- Helper test: `create(inputs: Vec<PathBuf>, out: &Path, format: ArchiveFormat, password: Option<&str>)` dan `extract(archive: &Path, dest: &Path, password: Option<&str>)`, keduanya mengembalikan `Result<OperationSummary, RustyRarError>`. `extract` memakai `overwrite: true`. `mode(path: &Path) -> u32` mengembalikan `st_mode & 0o7777` tanpa mengikuti link. `const FORMATS: [ArchiveFormat; 3] = [TarGz, Zip, SevenZ]`.

- [ ] **Step 1: Tulis test** di `unix_fidelity.rs`, diawali `#![cfg(unix)]`:

```rust
#[test]
fn executable_bit_survives_roundtrip() {
    for format in FORMATS {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("pkg");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("run.sh"), "#!/bin/sh\n").unwrap();
        fs::write(src.join("data.txt"), "x").unwrap();
        fs::set_permissions(src.join("run.sh"), Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(src.join("data.txt"), Permissions::from_mode(0o644)).unwrap();
        let archive = tmp.path().join(format!("a.{}", format.extension()));
        create(vec![src], &archive, format, None).unwrap();

        // File lama dengan mode lain tidak boleh menentukan mode baru.
        let out = tmp.path().join("out");
        fs::create_dir_all(out.join("pkg")).unwrap();
        fs::write(out.join("pkg/run.sh"), "old").unwrap();
        fs::set_permissions(out.join("pkg/run.sh"), Permissions::from_mode(0o600)).unwrap();
        extract(&archive, &out, None).unwrap();
        assert_ne!(mode(&out.join("pkg/run.sh")) & 0o100, 0, "{format:?}");
        assert_eq!(mode(&out.join("pkg/data.txt")) & 0o111, 0, "{format:?}");
    }
}
```

Tambahkan dua test TAR yang arsipnya ditulis langsung dengan `tar::Builder`:
  - `setuid_is_stripped`: header mode `0o6755`, hasilnya `mode & 0o7000 == 0` dan `mode & 0o100 != 0`.
  - `zero_mode_uses_system_default`: header mode `0`, hasilnya `mode & 0o600 == 0o600`.

- [ ] **Step 2:** Commit, push, tunggu CI. Expected: `executable_bit_survives_roundtrip` dan `setuid_is_stripped` gagal pada bit `0o100`.
- [ ] **Step 3: Implementasi `create_output_file`.** Unix: jika `symlink_metadata` menunjukkan file reguler, hapus dulu. Lalu buka dengan `write(true).create_new(true)`, ditambah `.mode(m & 0o777)` hanya jika `m & 0o777 != 0`. OS lain: `File::create`.
- [ ] **Step 4: Ekstrak.** Ganti `File::create(&target)` di `extract_tar_stream`, `extract_zip`, `extract_7z`, dan `extract_rar`. Sumber mode: `header().mode()`, `entry.unix_mode()`, `unix_mode(entry)`, dan `rar_unix_mode`. File tunggal `.gz` dan `.zst` tetap memakai `File::create`.
- [ ] **Step 5: RAR.** Tulis `fn rar_unix_mode(file_attr: u32) -> Option<u32>` beserta unit test: `0o100755` menghasilkan `Some(0o100755)`, sedangkan `0x20`, `0o040755`, `0o100000`, dan `0x0001_81A4` menghasilkan `None`. Syaratnya: nilai maksimal `0xFFFF`, `& 0o170000 == 0o100000`, dan `& 0o400 != 0`.
- [ ] **Step 6: Buat arsip.** ZIP: `file_options.unix_permissions(mode)` per file. 7z: `has_windows_attributes = true` dan `windows_attributes = 0x8000 | (mode << 16)` untuk file reguler. Keduanya hanya jika `item.mode` berisi nilai.
- [ ] **Step 7:** Commit `fix(core): keep Unix file permissions`. Push dan tunggu CI. Expected: lulus di Ubuntu dan Windows.

---

### Task 4: Ekstrak symlink dan hardlink

**Files:**
- Create: `crates/rustyrar-core/src/links.rs`
- Modify: `lib.rs`, `formats/{tar,zip,sevenz}_fmt.rs`
- Test: `crates/rustyrar-core/tests/unix_fidelity.rs`

**Interfaces:**
- Consumes: helper test dan `unix_mode` dari Task 3.
- Produces, semuanya `pub(crate)` di `links.rs`:
  - `fn check_symlink_target(link_path: &str, target: &str) -> Result<(), String>`, dengan `Err` berisi alasan.
  - `PendingLink::symlink(entry: &str, target: &str) -> Result<PendingLink, RustyRarError>`
  - `PendingLink::hardlink(entry: &str, source: &str) -> Result<PendingLink, RustyRarError>`
  - `fn read_symlink_target(entry: &str, reader: &mut dyn Read) -> Result<String, RustyRarError>`, maksimal 4096 byte dan wajib UTF-8.
  - `fn create_links(dest_root: &Path, links: &[PendingLink], overwrite: bool, tracker: &ProgressTracker, cancel: &CancelToken) -> Result<(), RustyRarError>`

- [ ] **Step 1: Unit test** di `links.rs`:

```rust
#[test]
fn symlink_target_rules() {
    for (link, target) in [("a/l", "b"), ("a/l", "../x"), ("a/b/l", "../../x/y"), ("l", "./x"), ("a/l", "..")] {
        assert!(check_symlink_target(link, target).is_ok(), "{link} -> {target}");
    }
    for (link, target) in [("a/l", "/etc/passwd"), ("a/l", "../../x"), ("l", ".."), ("a/l", "b/../x"), ("a/l", ""), ("a/l", "x\0y")] {
        assert!(check_symlink_target(link, target).is_err(), "{link} -> {target}");
    }
}
```

- [ ] **Step 2: Integration test.** Arsip ditulis langsung dengan `tar::Builder`, `ZipWriter::add_symlink`, dan `SevenZWriter`. Entri symlink 7z memakai atribut `0x8000 | (0o120777 << 16)` dan isinya adalah target.

| Test | Arsip | Assertion |
|---|---|---|
| `extracts_symlinks` | TAR, ZIP, 7z: `pkg/run.sh`, `pkg/link -> run.sh`, `pkg/up/l -> ../run.sh` | `read_link` sama persis, isi lewat link terbaca |
| `rejects_unsafe_symlinks` | TAR, ZIP, 7z: `pkg/l` ke `/etc/passwd`, `../../x`, dan `b/../../x` | `UnsafePath`, `pkg/l` tidak ada |
| `rejects_link_below_link` | TAR: folder `real/`, `d -> real`, `d/l -> x` | `UnsafePath`, `real/l` tidak ada |
| `files_never_written_through_archive_link` | TAR: `d -> real`, lalu file `d/f` dan folder `real/` | `Err`, `real/f` tidak ada |
| `extracts_hardlinks` | TAR: file `a`, hardlink `sub/b` ke `a` | isi sama |
| `rejects_bad_hardlinks` | TAR: hardlink ke `missing`, dan ke `../x` | `Err` untuk keduanya |
| `selection_applies_to_links` | TAR: dua symlink, satu dipilih | hanya yang dipilih ada |
| `existing_link_needs_overwrite` | TAR berisi satu symlink, diekstrak dua kali | `overwrite: false` menghasilkan `AlreadyExists` |
| `reextract_over_previous_result` | TAR: file mode `0o444` dan symlink, diekstrak dua kali | kedua kali `Ok`, isi benar |
| `destination_behind_symlink` | TAR dengan symlink, tujuan `alias -> realdir` | `Ok`, link ada |
| `skips_pax_global_header` | TAR diawali entri `EntryType::XGlobalHeader` bernama `pax_global_header` | tidak ada di daftar maupun di disk |

- [ ] **Step 3:** Commit, push, tunggu CI. `links.rs` pada tahap ini berisi fungsi yang mengembalikan `Err("unimplemented")` agar bisa dicompile. Expected: test di atas gagal, kecuali yang memang mengharapkan `Err`.
- [ ] **Step 4: Implementasi `links.rs`.**
  - Target symlink: tidak kosong, tanpa NUL, tidak diawali `/`. `.` dilewati. `..` hanya sah sebelum komponen biasa pertama, dan jumlahnya tidak melebihi kedalaman folder induk link.
  - `create_links`, berurutan sesuai arsip: telusuri setiap folder induk di bawah `dest_root` dengan `symlink_metadata`. Buat jika belum ada, tolak dengan `UnsafePath` jika bukan direktori asli. `dest_root` sendiri boleh berupa symlink.
  - Lokasi link sudah terisi: direktori menghasilkan `AlreadyExists`. Selain itu hapus jika `overwrite`, atau `AlreadyExists` jika tidak.
  - Hardlink: sumber diperiksa sebelum lokasi link dihapus. Folder induk sumber harus direktori asli, sumbernya file reguler, dan bukan lokasi link itu sendiri. Pakai `hard_link`, lalu `copy` jika gagal.
  - Panggil `cancel.check()` dan `tracker.inc_files(1)` per link.
- [ ] **Step 5: Sambungkan ke tiga format**, di balik `cfg(unix)`. Link diperiksa setelah `normalize_archive_entry_path` dan `matches_selection`, ditampung, lalu `create_links` dipanggil setelah semua file selesai. Entri link tidak melewati `sanitize_extract_path`, karena fungsi itu menolak symlink lama yang sah untuk ditimpa. Total file ZIP mencakup link. Kode TAR lama untuk link dipertahankan di `cfg(not(unix))`.
- [ ] **Step 6:** Lewati `is_pax_global_extensions()` di list, extract, test, dan preview TAR, dengan syarat `cfg!(unix)`.
- [ ] **Step 7:** Commit `fix(core): extract symlinks and hard links safely`. Push dan tunggu CI. Expected: lulus.

---

### Task 5: Symlink dan file khusus saat membuat arsip

**Files:**
- Modify: `crates/rustyrar-core/src/formats/{mod,tar_fmt,zip_fmt,sevenz_fmt}.rs`
- Test: `crates/rustyrar-core/tests/unix_fidelity.rs`

**Interfaces:**
- Consumes: `check_symlink_target` (Task 4), `InputItem::mode` (Task 3).
- Produces: field `InputItem::symlink_target: Option<String>`. Jika berisi nilai, `is_dir` bernilai false dan `size` bernilai 0.

- [ ] **Step 1: Tulis test**, masing-masing untuk semua `FORMATS`:

| Test | Input | Assertion |
|---|---|---|
| `symlinks_survive_roundtrip` | `pkg/` berisi `f`, `link -> f`, `dirlink -> sub`, `broken -> nothing` | ketiga `read_link` sama setelah diekstrak |
| `encrypted_symlinks_survive_roundtrip` | sama, ZIP dan 7z dengan password `secret` | sama |
| `outside_file_link_is_stored_as_content` | `pkg/abs` ke path absolut sebuah file, `pkg/rel -> ../outside.txt` | hasilnya file reguler dengan isi target |
| `outside_dir_link_is_an_error` | `pkg/abs` ke path absolut sebuah direktori | `InvalidInput`, pesannya memuat `pkg/abs` |
| `selected_directory_link_is_followed` | input langsung `alias -> pkg` | `alias/f` ada dengan isi benar |
| `fifo_is_an_error` | `pkg/pipe`, dibuat dengan perintah `mkfifo` | `InvalidInput` memuat `pipe`, selesai dalam 10 detik (jalankan di thread, tunggu lewat `recv_timeout`) |

- [ ] **Step 2:** Commit, push, tunggu CI. Expected: semua test baru gagal. `fifo_is_an_error` gagal karena batas waktu.
- [ ] **Step 3: `collect_input_items`**, di balik `cfg(unix)`:
  - Entri dengan `depth() == 0` memakai `fs::metadata`, sehingga link yang dipilih langsung diikuti.
  - Symlink lain diperiksa dengan `check_symlink_target(rel, target)`. `rel` adalah path entri setelah `strip_prefix(raw_input)`, jadi batasnya folder input.
  - Lolos: isi `symlink_target`. Tidak lolos tetapi menunjuk file reguler: simpan sebagai file biasa dengan `size` dan `mode` milik target. Selain itu: `InvalidInput` yang memuat path.
  - Target non-UTF-8, FIFO, socket, dan device: `InvalidInput` yang memuat path.
- [ ] **Step 4: Writer.**
  - TAR: header dari `symlink_metadata`, `set_size(0)`, lalu `append_link`.
  - ZIP: `add_symlink` dengan `file_options`, agar target ikut terenkripsi.
  - 7z: `SevenZArchiveEntry::new()`, bukan `from_path` yang mengikuti link. Atributnya `0x8000 | (0o120777 << 16)`, isinya byte target.
  - Setiap link memanggil `tracker.inc_files(1)`.
- [ ] **Step 5:** Commit `fix(core): store symlinks and refuse special files`. Push dan tunggu CI. Expected: lulus.

---

### Task 6: TAR.XZ dan TAR.BZ2

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock`, `crates/rustyrar-native/Cargo.lock`, `crates/rustyrar-core/Cargo.toml`
- Modify: `crates/rustyrar-core/src/{model,detect,ops}.rs`, `formats/tar_fmt.rs`
- Modify: `crates/rustyrar-cli/src/main.rs`, `crates/rustyrar-native/src/dialogs.rs`, `scripts/dev.rustyrar.app.desktop`
- Test: `crates/rustyrar-core/tests/tar_xz_bz2.rs`

**Interfaces:** Produces: `ArchiveFormat::TarXz` (label `TAR.XZ`, ekstensi `tar.xz`) dan `ArchiveFormat::TarBz2` (label `TAR.BZ2`, ekstensi `tar.bz2`).

- [ ] **Step 1: Dependensi.** Di `[workspace.dependencies]`, lalu `.workspace = true` di core:

```toml
bzip2 = { version = "0.6", default-features = false, features = ["bzip2-sys"] }
lzma-rust2 = { version = "0.26", default-features = false, features = ["std", "encoder", "optimization", "xz"] }
```

Di kedua lockfile, pada paket `rustyrar-core`, sisipkan `"bzip2 0.6.1",` setelah `base64` dan `"lzma-rust2",` setelah `flate2`. CI memakai `--locked`, jadi suntingan yang salah langsung ketahuan.

- [ ] **Step 2: Tulis test** dengan API publik saja agar tetap bisa dicompile. Arsip dibuat di dalam test dengan `XzWriter` dan `BzEncoder`:
  - `lists_previews_tests_and_extracts`: untuk kedua format, `format_label` benar, preview memuat isi, `test_archive` bernilai `ok`, dan isi hasil ekstrak sama.
  - `detects_by_content`: arsip yang sama dinamai `download` tanpa ekstensi tetap dikenali.
  - `reads_multi_stream`: byte TAR dibelah dua, tiap bagian dikompresi terpisah, lalu digabung.
  - `folder_name_drops_suffix`: `archive_folder_stem` menghasilkan `a` untuk `.tar.xz`, `.txz`, `.tar.bz2`, `.tbz2`, dan `.tbz`.
  - `truncated_xz_is_an_error`: setengah file, `test_archive` dan `extract_archive` menghasilkan `Err`.
  - `plain_xz_and_creation_are_unsupported`: `.xz` berisi teks dan `create_archive` ke format baru menghasilkan `UnsupportedFormat`.
- [ ] **Step 3:** Commit, push, tunggu CI. Expected: gagal dengan `unsupported archive format`. Untuk test pembuatan arsip, tambahkan assertion-nya bersama varian di Step 4.
- [ ] **Step 4: Implementasi.**
  - Di `tar_fmt.rs`, buat `fn open_tar_stream(path: &Path, format: ArchiveFormat) -> Result<Box<dyn Read>, RustyRarError>` untuk kelima varian TAR. Ganti blok `match` berulang di list, extract, test, dan preview dengan fungsi ini.
  - XZ: `XzReader::new_mem_limit(reader, true, 512 * 1024)`. BZ2: `bzip2::read::MultiBzDecoder`.
  - Magic: `FD 37 7A 58 5A 00`, serta `BZh` diikuti digit 1 sampai 9 dan `31 41 59 26 53 59`. Kembalikan varian TAR jika ekstensinya cocok atau ada header `ustar` di dalamnya. Selain itu `None`.
  - Pesan di `create_archive` menjadi `creating {} archives is not supported`.
  - Teks bantuan CLI `Extract` menyebut `.tar.xz` dan `.tar.bz2`.
- [ ] **Step 5: Desktop.** Filter Linux di `open_archive_dialog` ditambah `tzst`, `xz`, `txz`, `bz2`, `tbz2`, dan `tbz`. `MimeType` ditambah `application/x-xz-compressed-tar;application/x-bzip2-compressed-tar;application/x-bzip-compressed-tar;`.
- [ ] **Step 6:** Commit `feat(core): read tar.xz and tar.bz2 archives`. Push dan tunggu CI. Expected: lulus, termasuk job native.

---

### Task 7: Profil release dan pembuatan paket

**Files:**
- Modify: `Cargo.toml`, `crates/rustyrar-native/Cargo.toml`
- Create: `packaging/linux/build-packages.sh`, `packaging/linux/rustyrar.spec`, `packaging/linux/UnRAR-license.txt`, `.github/workflows/linux.yml`

**Interfaces:** Produces:
- `packaging/linux/build-packages.sh <versi> <release>`, dijalankan dari root repo setelah kedua build release.
- `dist/RustyRAR-<versi>-<release>-x86_64.AppImage` dan `dist/rustyrar-<versi>-<release>.x86_64.rpm`, diunggah sebagai artifact `linux-packages`.

- [ ] **Step 1: Profil** di kedua `Cargo.toml`, commit terpisah `build: optimize release binaries`:

```toml
[profile.release]
lto = "fat"
codegen-units = 1
strip = "symbols"
```

- [ ] **Step 2: Lisensi.** Salin `vendor/unrar/license.txt` dari crate `unrar_sys` 0.5.8 tanpa perubahan.
- [ ] **Step 3: `rustyrar.spec`.** Binary tidak dicompile ulang.
  - `debug_package` bernilai `%{nil}`. `License: MIT AND LicenseRef-UnRAR`. Versi, release, dan path repo masuk lewat `--define`.
  - `Requires`, masing-masing dengan akhiran `()(64bit)`: `libEGL.so.1`, `libGL.so.1`, `libwayland-client.so.0`, `libwayland-egl.so.1`, `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libX11.so.6`, `libX11-xcb.so.1`, `libXcursor.so.1`, `libXi.so.6`.
  - `Recommends: xdg-desktop-portal`.
  - Isi: dua binary di `%{_bindir}`, `dev.rustyrar.app.desktop`, ikon `dev.rustyrar.app.png` ukuran 128 (`desktop/src-tauri/icons/128x128.png`) dan 256 (`.github/assets/logo.png`) di `hicolor`, serta dua file lisensi.
- [ ] **Step 4: `build-packages.sh`**, dengan `set -euo pipefail`:
  - Gagal jika `objdump -p` pada salah satu binary menampilkan `NEEDED` berisi `libbz2`.
  - Gagal jika soname di `Requires` tidak ditemukan dalam binary GUI (`grep -aq`). Hapus dari spec jika memang tidak dipakai.
  - Jalankan `desktop-file-validate`, lalu `rpmbuild -bb` dengan `_topdir` sementara.
  - AppDir berisi binary GUI, `AppRun` sebagai symlink ke `usr/bin/rustyrar-desktop`, `.desktop` dan ikon 256 di root serta di `usr/share`, dan kedua lisensi.
  - Unduh `appimagetool` dan `runtime-x86_64` dari rilis yang dikunci, periksa dengan `sha256sum -c`, lalu jalankan dengan `APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64` dan `--no-appstream --runtime-file`.
- [ ] **Step 5: `linux.yml`, job `build`** di `ubuntu-latest` dengan container `almalinux:9`:
  - Pemicu: `push` ke semua branch dan tag `v*-linux.*`, `pull_request`, `workflow_dispatch`. `paths-ignore`: `website/**` dan `docs/**`. `permissions: contents: read`.
  - Paket dipasang sebelum checkout: `gcc-c++ make pkgconf-pkg-config git-core rpm-build desktop-file-utils file xz bzip2`. Jika linker meminta library lain, tambahkan paket `-devel`-nya, kecuali `bzip2-devel`.
  - Rust stable lewat `rustup`, profil `minimal`.
  - Versi dibaca dari `crates/rustyrar-native/Cargo.toml`. Pada tag, nama tag harus cocok persis dengan `v<versi>-linux.<angka>`, dan angka itu menjadi release. Selain tag, release bernilai `0.<run_number>`.
  - Urutan: test core dan CLI, build release GUI dan CLI, `build-packages.sh`, unggah artifact dengan `if-no-files-found: error`.
  - Action dikunci ke SHA: `checkout` `3d3c42e5aac5ba805825da76410c181273ba90b1` (v7.0.1), `upload-artifact` `cf430e030ddbb5b0abf93d22962f4752f3646cd9` (v7.0.2).
- [ ] **Step 6:** Jalankan `bash -n` pada script dan `grep` sisa wrapper. Commit `build(linux): create AppImage and RPM packages`. Push, tunggu `linux.yml` dan `test.yml`. Expected: artifact berisi tepat satu AppImage dan satu RPM.

---

### Task 8: Uji asap paket

**Files:**
- Create: `packaging/linux/smoke-test.sh`
- Modify: `.github/workflows/linux.yml`

**Interfaces:** Consumes: artifact `linux-packages`. Produces: `smoke-test.sh <perintah GUI...>`, keluar dengan 0 hanya jika hasil ekstrak benar.

- [ ] **Step 1: `smoke-test.sh`.** Buat `bundle.tar.xz` dengan `tar` sistem, berisi `pkg/run.sh` (mode 755, mencetak `rustyrar-ok`) dan `pkg/link -> run.sh`. Lalu:

```bash
timeout 60 "$@" extract --to-folder "$work/bundle.tar.xz"
out="$work/bundle/pkg"
[ "$(readlink "$out/link")" = run.sh ]
[ "$("$out/link")" = rustyrar-ok ]
```

Jendela menutup sendiri setelah sukses dan tetap terbuka saat error, jadi `timeout` menangkap kegagalan.

- [ ] **Step 2: Job `smoke-rpm`**, container `fedora:45`:
  - Pasang hanya RPM dengan `dnf install -y ./rustyrar-*.rpm`. Setiap soname dari spec harus muncul di `ldconfig -p` sebelum paket lain dipasang, supaya dependensi yang kurang tidak tertutup oleh Xvfb.
  - CLI: `rustyrar create` lalu `rustyrar extract` pada folder berisi script executable dan symlink, kemudian periksa keduanya.
  - Pasang `xorg-x11-server-Xvfb mesa-dri-drivers xz`. Jalankan `LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a packaging/linux/smoke-test.sh rustyrar-desktop`.
- [ ] **Step 3: Job `smoke-appimage`**, runner `ubuntu-22.04`:
  - Pasang `xvfb fuse3 libgl1-mesa-dri libegl1 libxkbcommon-x11-0 libxcursor1 libxi6`. Hapus `libfuse2`, lalu pastikan `libfuse.so.2` tidak ada di `ldconfig -p`.
  - Jalankan uji asap yang sama terhadap AppImage, tanpa `--appimage-extract-and-run`.
- [ ] **Step 4:** Kedua job memakai `needs: build` dan `download-artifact` `9000827ccba6bdab643e8b6fd33ac0654aef8333` (v8.0.2).
- [ ] **Step 5: Buktikan ujinya bisa gagal.** Ubah sementara isi yang diharapkan menjadi `salah`, push, dan pastikan kedua job merah. Kembalikan.
- [ ] **Step 6:** Commit `ci(linux): smoke-test packages on clean systems`. Push dan tunggu CI. Expected: semua job lulus.

---

### Task 9: Job rilis dan README

**Files:** Modify: `.github/workflows/linux.yml`, `README.md`

- [ ] **Step 1: Job `test`:** `if: startsWith(github.ref, 'refs/tags/')`, `uses: ./.github/workflows/test.yml`.
- [ ] **Step 2: Job `release`:** syarat tag yang sama, `needs: [build, smoke-rpm, smoke-appimage, test]`, `permissions: contents: write`. Buat `SHA256SUMS.txt` berisi nama file tanpa path, lalu `gh release create "$GITHUB_REF_NAME" --repo "$GITHUB_REPOSITORY" --verify-tag --generate-notes` dengan ketiga file.
- [ ] **Step 3: README.** Tambahkan ke bagian Linux:
  - Tautan `https://github.com/RigenEdnu/Rustyrar/releases` dan perintah pasang: `sudo dnf install ./rustyrar-*.rpm`, serta `chmod +x` lalu jalankan AppImage.
  - Batas bawah sistem dan kebutuhan `fusermount3`.
  - Keterbatasan: drag and drop belum jalan di Wayland, tanpa update otomatis, dan symlink di dalam RAR tidak dipulihkan.
  - Baris `.tar.xz` / `.txz` dan `.tar.bz2` / `.tbz2` di tabel format, dengan Create bernilai `Extract-only`.
- [ ] **Step 4:** Commit terpisah untuk workflow dan README. Push dan tunggu CI. Expected: lulus, `test` dan `release` dilewati karena bukan tag.

---

### Task 10: Pemeriksaan akhir dan rilis

- [ ] **Step 1:** Review seluruh branch terhadap spec, terutama `links.rs` dan `fsutil.rs`.
- [ ] **Step 2:** Unduh artifact dengan `gh run download` dan berikan path-nya ke pengguna.
- [ ] **Step 3: Uji manual oleh pengguna** di Fedora GNOME Wayland: jendela dan ikon tampil, dialog buka dan simpan jalan, buat lalu ekstrak ZIP, dan buka `.tar.xz` lewat Open With di Nautilus.
- [ ] **Step 4:** Setelah pengguna setuju, gabungkan ke `dev` mengikuti superpowers:finishing-a-development-branch.
- [ ] **Step 5:** Setelah pengguna setuju secara terpisah, buat dan push tag `v0.3.7-linux.1`. Expected: rilis berisi tepat tiga file, dan `sha256sum -c SHA256SUMS.txt` lulus pada hasil unduhan.

## Batasan yang diketahui

Nama file berisi `\`, misalnya unit systemd `dev-disk\x2dby.device`, tetap diubah menjadi `/`. Itu bagian dari proteksi path yang ada dan tidak diubah di rencana ini.
