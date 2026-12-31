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

## Pasang CLI tanpa Rust

Unduh binary dari GitHub Releases. Tidak perlu memasang Rust.

| Sistem | Berkas |
| --- | --- |
| Windows x64 | `sorsa-lens-windows-x64.exe` |
| macOS Apple Silicon | `sorsa-lens-macos-arm64` |
| macOS Intel | `sorsa-lens-macos-x64` |
| Linux x64 | `sorsa-lens-linux-x64` |

Cocokkan checksum di `SHA256SUMS`.

### Windows (PowerShell)

```powershell
.\sorsa-lens-windows-x64.exe --help
.\sorsa-lens-windows-x64.exe lookup VitalikButerin --json
```

### macOS (Terminal)

```bash
chmod +x ./sorsa-lens-macos-arm64
xattr -d com.apple.quarantine ./sorsa-lens-macos-arm64
./sorsa-lens-macos-arm64 --help
./sorsa-lens-macos-arm64 lookup VitalikButerin --json
```

Binary macOS belum ditandatangani. Setelah diunduh, Gatekeeper memberi tanda karantina. Perintah `xattr` di atas menghapus tanda itu. Jika macOS masih menolak, buka System Settings → Privacy & Security lalu izinkan. Untuk Mac Intel, pakai `sorsa-lens-macos-x64`.

### Linux

```bash
chmod +x ./sorsa-lens-linux-x64
./sorsa-lens-linux-x64 --help
```

## Bangun CLI dari sumber

Windows 11, PowerShell. Pasang [Rust](https://rustup.rs/) dengan target MSVC, lalu:

```powershell
cd cli
cargo build --release
.\target\release\sorsa-lens.exe lookup VitalikButerin --json
```

macOS atau Linux, Terminal:

```bash
cd cli
cargo build --release
./target/release/sorsa-lens lookup VitalikButerin --json
```

Contoh lain di Windows:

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

Jika proses batch atau snapshot terputus, jalankan perintah yang sama lagi pada hari UTC yang sama. CLI akan melanjutkan dari berkas progres, mencoba ulang handle yang gagal, dan mengabaikan handle yang sudah dihapus dari daftar. `--no-resume` memulai dari awal dan mengganti berkas progres. Setelah proses selesai tanpa error, berkas progres dihapus.

Panduan lengkap untuk agen ada di [AGENTS.md](AGENTS.md). Contoh perintah siap tempel ada di [docs/agent-prompts.md](docs/agent-prompts.md).

## Refresh harian yang lebih hemat

Skor tetap diambil baru setiap kali CLI dijalankan. Yang dihemat hanyalah pencarian id akun.

- CLI menyimpan pemetaan handle ke id Sorsa di `.sorsa-lens-cache/handle-ids.json`. Handle yang sudah dikenal tidak perlu `suggest` lagi.
- Id cache dicek ulang dengan `GET /v1/accounts/<id>`. Jika akun 404, id tidak valid, atau `screen_name` sudah tidak cocok (misalnya setelah ganti nama), CLI kembali ke `suggest`.
- Tanggal data harian diambil sekali per proses dari `histories`, karena tanggal itu sama untuk akun yang dicek. `--slow` memakai jalur lama: `suggest` + akun + `histories` untuk setiap handle.
- Handle yang hari ini tidak punya profil Sorsa diingat sampai hari UTC berikutnya, lalu dicek lagi.

Untuk daftar 3.079 handle, jumlah permintaan kira-kira:

| Jalur | Permintaan | Perkiraan waktu pada jeda 150 ms |
| --- | --- | --- |
| Lama / `--slow` | 9.237 | sekitar 23 menit |
| Cepat, cache masih kosong | 6.159 | sekitar 15 menit |
| Cepat, cache sudah terisi | 3.080 | sekitar 8 menit |

Angka permintaan diukur pada server tiruan dengan 3.079 handle. Waktu dihitung dari jeda minimum 150 ms antarawal permintaan, sekitar 6,7 permintaan per detik. Pada uji langsung 4 handle, jalur cepat dengan cache terisi memakai 5 permintaan, jalur lama 12 permintaan, dan skornya sama.

## Flag dan berkas CLI

| Flag | Bawaan | Arti |
| --- | --- | --- |
| `--concurrency` | `3` | Permintaan bersamaan |
| `--spacing-ms` | `150` | Jeda minimum antarawal permintaan. Ke `api.sorsa.io` tidak bisa di bawah 150 |
| `--cache PATH` | folder data pengguna, atau `.sorsa-lens-cache/handle-ids.json` jika berkas lama itu sudah ada | Berkas cache handle ke id |
| `--no-cache` | mati | Jangan pakai cache id |
| `--slow` | mati | Pakai jalur lama untuk setiap handle |
| `--stats` | mati | Cetak jumlah permintaan ke stderr |
| `--max-age-days` | `14` | Buang skor yang lebih tua dari ini |
| `--allow-stale` | mati | Tetap tampilkan baris basi, dengan tanda |
| `--budget N` | mati | Berhenti setelah N permintaan dan simpan progres |
| `--wait-on-limit` | mati | Jika kena batas laju, tunggu lalu lanjut. Bawaan perintah lain tetap kode 3 |
| `--no-skip-fresh` | mati | Ambil ulang skor meski skor hari ini sudah tersimpan |
| `--json` / `--jsonl` | mati | Keluaran JSON |
| `--progress PATH` | `<out>.progress.jsonl` atau `<file>.progress.jsonl` | Berkas lanjut batch/snapshot |
| `--no-resume` | mati | Mulai ulang dan ganti berkas progres |

Berkas yang mungkin muncul:

- Cache id — Windows `%LOCALAPPDATA%\sorsa-lens\handle-ids.json`, macOS `~/Library/Application Support/sorsa-lens/handle-ids.json`, Linux `~/.local/share/sorsa-lens/handle-ids.json`. Jika `.sorsa-lens-cache/handle-ids.json` sudah ada di folder kerja, berkas lama itu tetap dipakai. Biarkan cache ada di antara refresh harian.
- `<out>.progress.jsonl` — hasil sementara jika batch atau snapshot terputus pada hari UTC yang sama.
- `today.json` — snapshot yang siap dipakai.
- `today.json.status.json` — catatan jika snapshot hari ini tidak menggantikan berkas lama. Status `kept_last_good` berarti snapshot lama dipertahankan.
- `today.json.incomplete.json` — hasil belum lengkap, hanya jika belum ada snapshot lama.

## Cadangan jika ada gangguan

- Jika id cache gagal, CLI mencari ulang lewat `suggest` dan hanya menerima kecocokan `screen_name` yang tepat.
- Jika batch atau snapshot terputus, jalankan perintah yang sama pada hari UTC yang sama. Handle yang sudah selesai tidak diambil ulang.
- Jika data hari ini belum tersedia, ada handle berstatus `error`, atau proses kena batas laju, `today.json` yang lama tidak ditimpa. Baca `today.json.status.json` sebelum memakai hasil itu sebagai data hari ini.
- Cache atau progres yang rusak dibangun ulang. Baris progres yang terpotong dibuang, lalu proses lanjut.
- Berkas keluaran, cache, dan progres ditulis secara atomik, jadi crash tidak meninggalkan berkas setengah jadi.

## Batas laju dan kode keluar

- Biarkan `--concurrency` di 3 dan `--spacing-ms` minimal 150, kecuali Anda memang perlu mengubahnya.
- CLI menghormati `Retry-After`, mencoba ulang 429/403/5xx, timeout, dan JSON rusak, lalu memperlambat diri setelah 429/403 dan pulih pelan-pelan.
- Setelah 6 respons 429/403 berturut-turut, CLI berhenti dengan kode keluar `3`. Tunggu, lalu jalankan perintah yang sama untuk melanjutkan. Jangan langsung mengulang tanpa jeda.
- Jangan scrape X. CLI hanya berbicara ke `api.sorsa.io`.

| Kode | Arti |
| --- | --- |
| `0` | Berhasil. `no_profile` bukan kegagalan |
| `1` | Kesalahan pemakaian/runtime, ada `status: "error"`, atau snapshot hari ini tidak diterbitkan |
| `2` | Kesalahan argumen |
| `3` | Berhenti karena 429/403 berulang |

## Alur harian yang disarankan

Jalankan setelah pembaruan Sorsa, sekitar **00:00 UTC / 07:00 WIB**. Contoh setelah 07:00 WIB:

```powershell
.\sorsa-lens-windows-x64.exe snapshot .\handles.txt --out .\kemarin.json
# tunggu pembaruan berikutnya, lalu setelah 07:00 WIB:
.\sorsa-lens-windows-x64.exe snapshot .\handles.txt --out .\hari-ini.json --stats
.\sorsa-lens-windows-x64.exe diff .\kemarin.json .\hari-ini.json --json
```

Jika `hari-ini.json.status.json` berisi `kept_last_good`, jangan bandingkan dulu. Data hari ini belum siap atau proses belum selesai. Tunggu, lalu jalankan snapshot yang sama lagi.

## Jadwalkan refresh harian

Jalankan setelah 07:00 WIB, misalnya 07:15 WIB. Set folder kerja scheduler ke folder yang berisi `handles.txt` dan berkas snapshot.

### Windows Task Scheduler

```powershell
schtasks /Create /TN "Sorsa Lens Daily" /SC DAILY /ST 07:15 /TR "C:\sorsa\sorsa-lens-windows-x64.exe snapshot C:\sorsa\handles.txt --out C:\sorsa\today.json" /RL LIMITED
```

Di Task Scheduler, set **Start in** ke `C:\sorsa`. Jika komputer memakai zona waktu WIB, 07:15 sudah setelah pembaruan 07:00 WIB.

### macOS launchd

Simpan sebagai `~/Library/LaunchAgents/io.sorsa.lens.plist`, lalu `launchctl load ~/Library/LaunchAgents/io.sorsa.lens.plist`. Contoh ini memakai 07:15 jika Mac disetel ke WIB:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>io.sorsa.lens</string>
  <key>WorkingDirectory</key><string>/Users/you/sorsa</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/you/sorsa/sorsa-lens-macos-arm64</string>
    <string>snapshot</string>
    <string>handles.txt</string>
    <string>--out</string>
    <string>today.json</string>
  </array>
  <key>StartCalendarInterval</key>
  <dict>
    <key>Hour</key><integer>7</integer>
    <key>Minute</key><integer>15</integer>
  </dict>
</dict>
</plist>
```

Cron di macOS juga bisa: `15 7 * * *` jika zona waktunya WIB.

### Linux cron atau systemd

Cron, jika jam sistem UTC:

```cron
15 0 * * * cd /home/you/sorsa && ./sorsa-lens-linux-x64 snapshot handles.txt --out today.json
```

systemd timer: `OnCalendar=*-*-* 00:15:00 UTC`, dan service `WorkingDirectory=/home/you/sorsa`.

## Refresh database harian

Untuk database sekitar 450 akun, pakai `refresh-db`. Perintah ini memperbarui CSV di tempat, menulis atomik, dan menyimpan salinan terakhir yang bagus di `<db>.last-good.csv`.

Urutan per akun:

1. Lewati akun yang `score_date`-nya sudah sama dengan pembaruan Sorsa hari ini.
2. Ambil skor saat ini dari `histories` beberapa seed berskor tinggi di database. Handle dicocokkan tanpa membedakan huruf besar-kecil, termasuk jika ada `@`. Tanggal peristiwa follow bukan tanggal skor; `score_date` diambil dari `histories[0].date` proses itu. Jika satu seed tidak menambah akun database, harvest berhenti. Kolom pengguna seperti `source`, `status_x`, dan `rank` tetap. Jalur pengambilan ditulis di `score_source`. Skor API utuh ditulis di `score_raw`, dan `score` dibulatkan ke 2 desimal.
3. Akun yang belum terisi diambil dengan `GET /v1/accounts/search?query=<handle>`. Satu permintaan mengembalikan skor saat ini. Endpoint itu tidak punya tanggal, jadi tanggal skor diambil dari satu panggilan `histories` per proses, lalu ditulis di `score_date`. Hasil search hanya dipakai jika `screen_name` cocok persis.
4. Jika kena batas laju, skor lama dan `score_date` lama tetap ada, `fresh` menjadi `false`, dan akun itu dicoba lagi setelah jeda. Skor tidak dikosongkan dan tidak diisi `0`.

`refresh-db` tidak berhenti dengan kode 3. Ia menunggu, lalu lanjut, sampai semua akun segar atau `--deadline-secs` habis. Bawaannya 1 permintaan per 4,5 detik (`--pace-ms 4500`), paling banyak 800 permintaan per jam, dan tidak lebih dari 10 permintaan dalam 30 detik, termasuk percobaan ulang. Setelah 429, jeda pertama 30 menit, lalu 60 menit. Batas waktu bawaannya 6 jam. Tidak ada proxy atau rotasi IP.

## Batas laju yang teramati

Pengamatan pada endpoint publik, bukan kuota resmi yang diterbitkan Sorsa:

- Blok terpicu oleh lonjakan sekitar 51 permintaan dalam sekitar 30 detik.
- Blok itu berlangsung lebih dari 25 menit dan hilang dalam sekitar 4 jam. Itu bukan kuota harian.
- Respons tidak membawa header rate-limit, retry, atau cache. CLI tidak bisa membaca sisa kuota dari header.
- 40 permintaan dengan jeda 1 per 3 detik berjalan tanpa blok.
- Karena itu `refresh-db` memakai jeda 4,5 detik dan penjaga lonjakan 10 permintaan / 30 detik.
- `400` dengan pesan `please first login` berarti handle tidak ketemu atau tidak dikenal, bukan blok.
- `400` dengan pesan `please buy premium for unlimit searches` pada jalur tanpa login diperlakukan sebagai sinyal batas: berhenti sebentar, lalu lanjut.
- Pada jalur login, pesan yang sama berarti kuota akun habis. `refresh-db` lalu lanjut di jalur tanpa login yang sudah diperlambat.

## Login akun sendiri

Aplikasi `app.sorsa.io` memanggil `https://api.sorsa.io/v1` dengan cookie sesi. Bundle publik memakai `credentials: "include"`. Jika cookie diteruskan secara eksplisit, helper aplikasi menulis header `Cookie`. Tidak ada pemakaian `Authorization: Bearer` pada panggilan API Sorsa di bundle yang dibaca. Preflight CORS mengizinkan header `Authorization`, tetapi itu bukan bukti aplikasi mengirimkannya. Tanpa cookie, `GET /v1/users/me` menjawab `401` `{"error":"Cookie is missing"}`. Refresh sesi di aplikasi adalah `POST /users/refresh-token`. Nama cookie sesi tidak tertulis di bundle publik, jadi CLI menerima seluruh nilai header `Cookie`.

Kuota pencarian gratis tidak ditulis sebagai angka atau jam reset di bundle. Yang ada hanya pesan `please buy premium for unlimit searches`. Jika API tidak memberi used/remaining/reset, tampilan menulis `unknown`.

CLI tidak login dan tidak menyimpan password. Satu akun pada satu waktu. Tidak ada rotasi akun.

Ambil token dari browser setelah login di `https://app.sorsa.io`:

1. Buka DevTools, tab Network.
2. Muat ulang halaman yang sudah login.
3. Pilih satu permintaan ke `api.sorsa.io`.
4. Salin nilai header request `Cookie`.
5. Atau pakai ekstensi Sorsa Lens: tombol **Copy token for sorsa-lens**, lalu simpan ke file token.

Simpan file token, mode 600 di Unix:

```bash
mkdir -p ~/.config/sorsa-lens
umask 077
printf '%s\n' 'PASTE_COOKIE_HERE' > ~/.config/sorsa-lens/token
chmod 600 ~/.config/sorsa-lens/token
```

macOS: `~/Library/Application Support/sorsa-lens/token`. Windows: `%APPDATA%\sorsa-lens\token`. Bisa juga `SORSA_TOKEN` atau `--auth-token`. Jangan commit file token. Jangan taruh token di log.

`refresh-db` selalu mulai di jalur tanpa login. Cookie akun hanya dipakai jika jalur tanpa login kena 429 atau sinyal batas. Setelah itu CLI mencatat `keyless_blocked_since` dan `keyless_next_probe_at`, mulai 30 menit lalu 60 menit. Pada waktu probe, CLI mengirim satu permintaan ringan. Jika berhasil, jalur tanpa login dipakai lagi. Jalur akun yang kena kuota dicatat sebagai `account_limited_since` dan `account_next_probe_at`, lalu diprobe lagi, bawaannya tiap jam. Jika kedua jalur terbatas, CLI menunggu probe yang lebih dulu, menjaga skor lama, dan tidak mengulang permintaan terus-menerus. Probe ikut penjaga lonjakan.

```bash
sorsa-lens status db.csv
sorsa-lens status db.csv --json
```

Perintah itu menampilkan jalur yang dipakai, sejak kapan terbatas, waktu probe berikutnya, hitungan mundur, dan jumlah permintaan hari ini per jalur. Popup ekstensi membaca file status yang Anda pilih dan menampilkan hitungan mundur yang sama. Tidak ada layanan jaringan di VPS.

```bash
sorsa-lens refresh-db db.csv
```

Laporan ada di `db.csv.refresh.json`: jumlah `fresh`, `stale`, `requests`, dan `http_429`.

Perkiraan untuk sekitar 450 akun, pada jeda 4,5 detik:

| Keadaan | Permintaan | Perkiraan waktu |
| --- | --- | --- |
| Semua baris sudah bertanggal hari ini | sekitar 1–2 untuk cek tanggal | beberapa detik |
| Harvest mengisi sebagian, sisanya satu search per akun | sekitar 450–500 | sekitar 35–40 menit |
| Hampir semua akun perlu search sendiri | sekitar 460 | sekitar 35 menit |

Angka itu perkiraan dari jeda 4,5 detik, bukan hasil ukur pada daftar sungguhan. Daftar akun asli tidak disimpan di repo ini. Uji memakai fixture sintetis `cli/tests/fixtures/sample-db.csv`.

Jalankan setelah **00:30 UTC / 07:30 WIB**.

Linux cron, jam UTC:

```cron
30 0 * * * cd /home/you/sorsa && ./sorsa-lens-linux-x64 refresh-db db.csv
```

systemd timer: `OnCalendar=*-*-* 00:30:00 UTC`.

Windows Task Scheduler: jalankan `sorsa-lens-windows-x64.exe refresh-db C:\sorsa\db.csv` setiap hari pukul 07:30 jika zona waktunya WIB. Set **Start in** ke folder database.

macOS launchd atau cron: 07:30 jika Mac memakai WIB, atau 00:30 UTC.

Jika laporan masih punya `stale` di atas 0, jalankan perintah yang sama lagi. Skor lama tetap di CSV.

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
