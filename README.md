# Sorsa Lens

Sorsa Lens adalah alat gratis dan terbuka untuk melihat skor Sorsa di akun X. Ada dua bagian:

1. **Ekstensi Chrome** — menampilkan lencana skor di samping handle di x.com dan twitter.com.
2. **Program baris perintah (CLI)** — untuk Anda dan agen AI: cari skor, proses daftar akun, temukan akun baru, simpan cuplikan, lalu bandingkan.

Tidak perlu login Sorsa. Tidak perlu kunci API. Data diambil dari endpoint publik `https://api.sorsa.io`.

## Apa yang ditampilkan

Sorsa menilai akun kripto dari siapa yang mengikuti mereka. Skor **bukan real-time**. Sorsa memperbarui skor **sekali sehari**, sekitar **00:00 UTC (07:00 WIB)**.

Tingkat skor:

| Skor | Tingkat |
| --- | --- |
| 0–99 | Unknown |
| 100–499 | Noted |
| 500–999 | Credible |
| 1000–1999 | Significant |
| 2000 ke atas | Supreme |

Lencana di X menampilkan skor, warna tingkat, tag, dan perubahan harian (naik atau turun). Klik lencana untuk membuka `https://app.sorsa.io/profile/<handle>`.

Jika akun tidak punya profil Sorsa, lencana menampilkan **no Sorsa**.

## Pasang ekstensi (Load unpacked)

1. Unduh atau clone repositori ini ke folder yang akan Anda simpan. Jangan hapus folder itu setelah dipasang.
2. Buka Chrome, ketik `chrome://extensions` di bilah alamat, lalu Enter.
3. Nyalakan **Developer mode** di pojok kanan atas.
4. Klik **Load unpacked**.
5. Pilih folder `extension` (folder yang berisi `manifest.json`).
6. Buka [x.com](https://x.com) dan muat ulang halaman.

Jika lencana belum muncul, muat ulang tab X. Untuk skor baru setelah pembaruan harian, buka popup ekstensi lalu klik **Clear cache**.

Popup ekstensi berisi:

- saklar **Show tags**
- saklar **Show daily change**
- tombol **Clear cache**
- tanggal data terakhir

## Pakai CLI di Windows 11

Anda perlu [Rust](https://rustup.rs/). Di laptop AMD Windows 11, pasang target MSVC bawaan rustup (bukan GNU), lalu:

```powershell
cd cli
cargo build --release
.\target\release\sorsa-lens.exe lookup VitalikButerin --json
```

Contoh lain:

```powershell
.\target\release\sorsa-lens.exe lookup VitalikButerin lookonchain roham --jsonl
.\target\release\sorsa-lens.exe batch .\handles.txt --format csv --out .\hasil.csv
.\target\release\sorsa-lens.exe discover lookonchain --json
.\target\release\sorsa-lens.exe snapshot .\handles.txt --out .\hari-ini.json
.\target\release\sorsa-lens.exe diff .\kemarin.json .\hari-ini.json --json
```

`batch` bisa membaca txt, csv, atau baris seperti:

```text
1. @roham | Score 2704 | X: https://x.com/roham | Sorsa: https://app.sorsa.io/profile/roham
```

Jika proses batch atau snapshot terputus, jalankan perintah yang sama lagi pada hari UTC yang sama. CLI akan melanjutkan dari berkas progres, mencoba ulang handle yang gagal, dan mengabaikan handle yang sudah dihapus dari daftar. `--no-resume` memulai dari awal dan mengganti berkas progres. Setelah batch selesai tanpa error, berkas progres dihapus.

CLI menyimpan pemetaan handle ke id Sorsa di `.sorsa-lens-cache/handle-ids.json`, jadi refresh harian tidak perlu mencari ulang setiap akun. Skor tetap diambil baru setiap kali dijalankan. Jika data hari ini belum tersedia, snapshot lama tidak ditimpa.

Bawaan permintaan bersamaan adalah 3. Jangan dinaikkan terlalu tinggi.

Panduan lengkap untuk agen ada di [AGENTS.md](AGENTS.md). Contoh perintah siap tempel ada di [docs/agent-prompts.md](docs/agent-prompts.md).

## Kesegaran data

- Skor Sorsa berubah sekali sehari, sekitar 00:00 UTC / 07:00 WIB.
- Ekstensi menyimpan cache sampai pembaruan berikutnya, paling lama 24 jam.
- CLI mengambil skor terbaru saat dijalankan. Cache id hanya menghindari pencarian `suggest` berulang. Berkas progres batch/snapshot hanya dipakai untuk melanjutkan proses yang terputus pada hari UTC yang sama. Cuplikan yang sudah disimpan tidak diambil ulang, dan snapshot lama dipertahankan jika data hari ini belum siap.
- Angka yang tidak ada dari API dibiarkan kosong. Alat ini tidak mengarang skor.

## Privasi dan izin

Ekstensi hanya meminta:

- `storage` — menyimpan cache skor dan pengaturan popup
- izin host `https://api.sorsa.io/*` — mengambil data publik
- `declarativeNetRequestWithHostAccess` — menghapus header `Origin` pada permintaan ke `api.sorsa.io`, karena API menolak permintaan yang membawa Origin ekstensi Chrome

Ekstensi **tidak**:

- meminta login, cookie, kata sandi, atau dompet
- membaca isi tweet
- memakai `eval` atau kode jarak jauh
- mengirim data ke server selain `api.sorsa.io`

Yang dibaca dari halaman X hanyalah handle akun yang tampil.

## Arsitektur

```mermaid
flowchart LR
  X[x.com / twitter.com] --> CS[Content script]
  CS -->|handle saja| SW[Service worker]
  SW --> Cache[(chrome.storage)]
  SW --> API[api.sorsa.io publik]
  Popup[Popup] --> SW
  CLI[sorsa-lens CLI] --> API
  CLI --> Files[CSV / JSON / XLSX / snapshot]
```

Alur singkat:

1. Content script melihat handle di timeline, profil, balasan, daftar, dan kartu hover.
2. Service worker mencari kecocokan `screen_name` yang tepat, lalu mengambil skor.
3. Cache dipakai sampai 00:00 UTC berikutnya.
4. CLI memakai endpoint yang sama, dengan cache id, jeda adaptif, batas bersamaan, tulis atomik, dan berhenti jika kena 429/403 berulang.

## Kredit

Sorsa Lens ditulis dari nol. Ide antarmuka dipelajari dari dua ekstensi komunitas:

- [sorsa-score-for-x](https://github.com/marik8002/sorsa-score-for-x) oleh marik8002 — penempatan lencana di profil, kiriman, daftar, dan kartu hover, plus tombol hapus cache. Repositori itu tidak mencantumkan lisensi, jadi kodenya tidak disalin. Kelemahannya: perlu login Sorsa.
- [Sorsa-score](https://github.com/banzaan/Sorsa-score) oleh banzaan — memakai endpoint publik `api.sorsa.io`. Lisensi MIT. Kodenya tidak disalin. Kelemahannya: cache di memori tanpa kedaluwarsa, dan README menyebut real-time serta cache yang tidak sesuai kode.

Sorsa / TweetScout adalah layanan pihak ketiga. Proyek ini tidak berafiliasi dengan Sorsa.

## Lisensi

MIT. Lihat [LICENSE](LICENSE).
