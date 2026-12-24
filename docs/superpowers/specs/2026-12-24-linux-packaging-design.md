# Desain: Paket Linux RustyRAR (AppImage dan RPM)

Status: disetujui 2026-12-24
Cakupan: opsi B (packaging, perbaikan perilaku Linux, LTO)

## Tujuan

Pengguna Linux bisa memasang RustyRAR tanpa compile, dan hasil ekstrak atau
arsip buatannya benar menurut aturan Linux. Build hanya lewat GitHub Actions
di fork `RigenEdnu/Rustyrar`.

### Selesai jika

1. Push ke branch menghasilkan artifact AppImage dan RPM x86_64.
2. Tag rilis membuat GitHub Release berisi AppImage, RPM, dan `SHA256SUMS.txt`.
3. RPM terpasang lewat `dnf` di container Fedora bersih, lalu GUI dan CLI jalan.
4. AppImage jalan di Ubuntu 22.04 tanpa `libfuse2`.
5. Script executable dan symlink tetap utuh setelah dibuat lalu diekstrak
   sebagai TAR, ZIP, dan 7z.
6. `.tar.xz` dan `.tar.bz2` bisa dibuka, di-preview, dites, dan diekstrak.
7. Test core yang sudah ada tetap lulus di Linux dan Windows. Satu-satunya
   perubahan pada test lama ada di bagian 4.

### Di luar cakupan

- Kompresi ZIP paralel, pembacaan arsip di luar thread UI, batas 3.000 baris.
- Drag and drop Wayland, menu klik kanan, font CJK, notifikasi update.
- `.deb`, Flatpak, ARM64, tanda tangan GPG, repo DNF, metadata AppStream.
- Membuat `.tar.xz` atau `.tar.bz2`, serta file tunggal `.xz` atau `.bz2`.
- Memulihkan mtime, izin direktori, owner, ACL, dan xattr.
- GUI Tauri di `desktop/`.

### Yang tidak boleh terjadi

- Proteksi Zip-Slip melemah.
- Perilaku di Windows berubah, kecuali dukungan format baru dan profil release.
- Paket dirilis padahal test gagal.

## Pendekatan

| Opsi | Isi | Konsekuensi |
|---|---|---|
| A | Packaging saja | Cepat, tapi hasil ekstrak bisa rusak |
| **B, dipilih** | Packaging, perbaikan perilaku Linux, LTO | Aman dipakai, perubahan terkendali |
| C | Semua, termasuk performa dan integrasi desktop | Sulit diuji, makin jauh dari upstream |

Bundler Tauri tidak dipakai karena GUI-nya tertinggal di 0.3.1. GUI yang
dipaketkan adalah `crates/rustyrar-native`.

## Rancangan

### 1. Basis kode

Fast-forward ke `origin/dev` (`8222d6b`), yaitu upstream v0.3.7 ditambah dua
commit milik fork: test pembatalan dan `.github/workflows/test.yml`. Hasil kerja
digabung kembali ke `dev`.

### 2. Izin file

- Ekstrak: file dibuat dengan `mode & 0o777` lewat `OpenOptionsExt::mode`,
  sehingga umask diterapkan kernel. Bit setuid, setgid, dan sticky dibuang.
- Tanpa informasi mode, atau mode bernilai 0: pakai default sistem.
- Saat menimpa, file reguler lama dihapus lalu dibuat baru agar mode berlaku.
- Buat arsip: ZIP memakai `unix_permissions`. 7z memakai atribut Unix
  (`0x8000 | st_mode << 16`). TAR sudah menyimpan mode.
- RAR: mode hanya dipakai jika `file_attr` jelas berupa mode Unix untuk file
  reguler dan bisa dibaca pemiliknya. Library tidak memberi tahu OS asal arsip.
- Semua di balik `cfg(unix)`.

### 3. Symlink dan hardlink

Ekstrak TAR, ZIP, dan 7z:

- Link dibuat setelah semua file selesai ditulis, sehingga tidak ada file dalam
  arsip yang bisa ditulis melalui link dari arsip yang sama.
- Target symlink harus relatif, dan `..` hanya boleh di awal target.
- Hasil target, dihitung dari folder link, harus tetap di dalam folder tujuan.
- Folder induk link harus direktori asli, bukan jalur lewat symlink.
- Pelanggaran menghentikan ekstraksi dengan `UnsafePath`, seperti sekarang.
- Jika `overwrite` aktif, symlink lama di lokasi link boleh diganti. Direktori
  tidak pernah diganti.
- File biasa tetap ditolak jika lokasinya sudah berupa symlink.
- Hardlink TAR: sumber harus file reguler di dalam folder tujuan. Pakai
  `hard_link`, fallback ke `copy`. Sumber yang tidak ada menghasilkan error.
- Pilihan entri dan pembatalan juga berlaku untuk link.

Buat TAR, ZIP, dan 7z:

- Symlink di dalam folder disimpan sebagai symlink jika lolos aturan ekstrak di
  atas, dengan folder input sebagai batasnya. Jadi `project/l -> ../lain.txt`
  dianggap keluar folder. Symlink rusak yang lolos aturan ikut disimpan.
- Symlink yang tidak lolos, misalnya absolut atau keluar
  folder: jika menunjuk file reguler, isinya yang disimpan, seperti sekarang.
  Jika menunjuk direktori atau rusak, pembuatan arsip berhenti dengan error yang
  menyebut path-nya. Dengan begitu RustyRAR tidak membuat arsip yang ditolaknya
  sendiri.
- Perilaku sekarang sebagai pembanding: symlink ke direktori menggagalkan TAR
  dan ZIP, sedangkan 7z diam-diam menyimpannya sebagai direktori kosong.
- Symlink yang dipilih langsung sebagai input diikuti di semua format. Untuk
  file ini sudah berlaku. Untuk direktori ini perbaikan baru pada TAR dan ZIP.
- FIFO, socket, dan device ditolak dengan error jelas. Sekarang FIFO bisa
  membuat proses menggantung.

Symlink RAR tidak ditangani: `unrar` 0.5.8 tidak menyediakan data targetnya.
Di Windows, perilaku link tidak berubah.

### 4. Nama file

Pemeriksaan nama perangkat Windows (`aux`, `con`, `nul`, dan lainnya) hanya
berlaku di Windows. Pemeriksaan `..`, path absolut, drive letter, dan NUL tetap
berlaku di semua OS.

Test `rejects_zip_slip_variants` mewajibkan `dir/CON.txt`
dan `nul` ditolak di semua OS. Dua kasus itu dipindah ke test khusus Windows.
Kasus lain di test tersebut tidak disentuh.

### 5. TAR.XZ dan TAR.BZ2

- Varian baru `TarXz` dan `TarBz2`, dengan `supports_create()` bernilai false.
- Dekoder: `lzma-rust2` 0.26 dan `bzip2` 0.6. Keduanya sudah ada di lockfile
  lewat `zip`, jadi tidak ada kode pihak ketiga baru.
- Arsip multi-stream didukung. Dekoder XZ diberi batas memori.
- Ekstensi: `.tar.xz`, `.txz`, `.tar.bz2`, `.tbz2`, `.tbz`. Magic bytes diperiksa
  dulu, lalu header TAR di dalamnya, mengikuti pola gzip.
- Filter dialog Linux, `MimeType` di file `.desktop`, dan README diperbarui.

### 6. Profil release

`lto` dan `codegen-units = 1` serta `strip` di `Cargo.toml` root (CLI) dan
`crates/rustyrar-native/Cargo.toml` (GUI, workspace terpisah). `panic` tidak
diubah.

### 7. Paket

Script packaging ada di `packaging/linux/`, dipanggil oleh workflow.

**RPM** (`rustyrar`), dibuat `rpmbuild` dari binary yang sudah dites:

- Isi: `/usr/bin/rustyrar-desktop`, `/usr/bin/rustyrar`, file `.desktop`, ikon
  128 dan 256 piksel, lisensi MIT, lisensi UnRAR.
- `Requires` untuk library yang dimuat saat runtime ditulis dalam bentuk soname:
  EGL, Wayland, xkbcommon, dan X11. Daftar akhirnya diverifikasi dari binary.
- `Recommends`: `xdg-desktop-portal`.

**AppImage**, GUI saja:

- `appimagetool` 1.9.1 dan `type2-runtime` 20251108, dikunci dengan SHA256.
- Library grafis, Wayland, dan X11 memakai milik sistem.

bzip2 dikompilasi statis: `bzip2-devel` tidak dipasang di container, sehingga
`bzip2-sys` memakai source bawaannya. CI memastikan `libbz2` tidak muncul di
daftar library binary.

Batas bawah sistem: x86_64 dan glibc 2.34, misalnya Ubuntu 22.04, Debian 12,
RHEL 9, dan Fedora 35 atau lebih baru.

### 8. Workflow

File `.github/workflows/linux.yml`:

1. **build**, container AlmaLinux 9: test core dan CLI, build release, buat
   AppImage dan RPM, unggah artifact.
2. **smoke-rpm**, container Fedora: pasang RPM, uji CLI dan GUI di Xvfb.
3. **smoke-appimage**, runner Ubuntu 22.04 tanpa `libfuse2`: uji GUI di Xvfb.
4. **test**, hanya untuk tag: memanggil `test.yml` lewat `workflow_call`.
5. **release**, hanya untuk tag dan setelah job 1 sampai 4 lulus: buat checksum
   dan GitHub Release.

`test.yml` yang sudah ada dipertahankan, dengan perubahan:

- Test core dan CLI juga dijalankan di Windows. Selama ini hanya di Ubuntu, jadi
  dijalankan dulu pada kode awal untuk mengetahui kegagalan yang sudah ada.
- Ditambah pemicu `workflow_call`, dan pemicu push dibatasi ke branch.
- Dua baris `apt-get` dibersihkan dari sisa wrapper lokal
  (`SUDO_ASKPASS="$__hermes_sudo_dir/a"`). CI tetap lulus dengan baris itu, tapi
  isinya tidak semestinya ada di repo.

Uji GUI menjalankan mode `extract --to-folder`. Jendelanya menutup sendiri
setelah sukses, lalu isi file dan bit executable diperiksa.

- Pemicu: push branch, pull request, dan tag `v*-linux.*`. Perubahan yang hanya
  menyentuh `website/` atau `docs/` dilewati.
- Tag memakai format `v0.3.7-linux.1` agar tidak bentrok dengan tag upstream.
  Hasilnya RPM versi 0.3.7 release 1. CI menolak tag yang versinya berbeda dari
  `rustyrar-native`.
- Izin default `contents: read`. Hanya job release yang mendapat
  `contents: write`.

## Pengujian

Test baru di `crates/rustyrar-core/tests/`, ditulis sebelum perbaikannya:

- Round-trip bit executable dan symlink untuk TAR, ZIP, dan 7z.
- Setuid dibuang.
- Symlink `../` yang aman diterima. Target absolut, target keluar folder, `..`
  di tengah target, dan link yang induknya symlink ditolak.
- Hardlink TAR terekstrak dengan isi benar.
- Symlink absolut ke file tersimpan sebagai isi file. Symlink absolut ke
  direktori menghasilkan error yang jelas.
- Symlink ke direktori yang dipilih langsung sebagai input diikuti.
- Folder berisi FIFO menghasilkan error, bukan menggantung.
- `aux.c` diterima di Linux.
- List, test, preview, dan ekstrak `.tar.xz` serta `.tar.bz2`.

Rust tidak terpasang di laptop, jadi test dijalankan oleh GitHub Actions.
Tampilan GUI, dialog file, dan Wayland asli diuji manual di Fedora GNOME
sebelum tag rilis dibuat.

## Risiko

- **OpenGL di Xvfb bisa tidak stabil.** Pakai renderer software Mesa. Uji GUI
  tidak boleh dilewati diam-diam jika gagal.
- **Penanganan link adalah kode keamanan.** Karena itu aturannya ketat, dan
  sebagian arsip dengan symlink absolut akan tetap ditolak.
- **Fork menyimpang dari upstream.** Commit core dipisah dari commit packaging
  agar perbaikannya bisa diajukan sebagai PR.

## Catatan

`rustyrar --version` akan menampilkan 0.3.1 karena upstream belum menaikkan versi
CLI. Nomor RPM mengikuti GUI, yaitu 0.3.7.

## Diserahkan ke pelaksana

Struktur helper internal, nilai batas memori XZ, jenis LTO, isi spec RPM, dan
versi action yang dipakai.
