# Sorsa Lens

Sorsa Lens menampilkan skor Sorsa untuk akun X. Ada ekstensi Chrome/Brave dan CLI `sorsa-lens`.

## For AI agents

Agen AI harus memakai [AGENTS.md](AGENTS.md) sebagai panduan utama. File itu berisi perintah tepat, kode keluar, lokasi file, dan aturan cookie. Jangan minta cookie di chat. Manusia yang menempel cookie.

Skor **bukan real-time**. Sorsa memperbarui skor sekali sehari, sekitar **00:00 UTC (07:00 WIB)**. CLI membaca endpoint publik `https://api.sorsa.io/v1`. Tidak perlu kunci API. Login Sorsa tidak wajib.

Target pemakaian harian adalah database sekitar **450 akun**, bukan daftar ribuan handle.

| Skor | Tingkat |
| --- | --- |
| di bawah 100 | Unknown |
| 100–499 | Noted |
| 500–999 | Credible |
| 1000–1999 | Significant |
| 2000 ke atas | Supreme |

Angka yang tidak ada dari API dibiarkan kosong. Alat ini tidak mengarang skor, tag, atau jumlah pengikut.

## Pasang

### Binary siap pakai

Unduh dari GitHub Releases. Rust tidak diperlukan. Cocokkan checksum di `SHA256SUMS`.

| Sistem | Berkas |
| --- | --- |
| Windows x64 | `sorsa-lens-windows-x64.exe` |
| macOS Apple Silicon | `sorsa-lens-macos-arm64` |
| macOS Intel | `sorsa-lens-macos-x64` |
| Linux x64 | `sorsa-lens-linux-x64` |
| Ekstensi | `sorsa-lens-extension-<version>.zip` |

Cocokkan checksum di `SHA256SUMS`. Zip ekstensi berisi `manifest.json` di akar zip.

Skrip pasang, tanpa hak admin:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\install-windows.ps1
```

```bash
bash tools/install-unix.sh
```

Skrip itu memasang CLI ke folder bin pengguna, menyalin ekstensi ke `Downloads/Sorsa-Extension` dengan `manifest.json` di akar folder itu, lalu membuka foldernya.

Windows, PowerShell:

```powershell
.\sorsa-lens-windows-x64.exe --help
```

macOS:

```bash
chmod +x ./sorsa-lens-macos-arm64
xattr -d com.apple.quarantine ./sorsa-lens-macos-arm64
./sorsa-lens-macos-arm64 --help
```

Binary macOS belum ditandatangani. `xattr` menghapus tanda karantina Gatekeeper. Untuk Mac Intel, pakai `sorsa-lens-macos-x64`. Jika macOS masih menolak, izinkan di System Settings → Privacy & Security.

Linux:

```bash
chmod +x ./sorsa-lens-linux-x64
./sorsa-lens-linux-x64 --help
```

### Bangun dari sumber

Pasang [Rust](https://rustup.rs/), lalu:

```bash
cd cli
cargo build --release
./target/release/sorsa-lens --help
```

Di Windows hasilnya `.\target\release\sorsa-lens.exe`.

### Ekstensi, Load unpacked

**Pilih folder yang langsung berisi `manifest.json`.** Jika Anda memilih folder induk, Brave atau Chrome menampilkan `Failed to load extension: Manifest file is missing or unreadable`.

Folder yang benar, setelah skrip pasang atau setelah zip diekstrak:

- Windows: `Downloads\Sorsa-Extension`
- macOS dan Linux: `~/Downloads/Sorsa-Extension`
- Dari repo, tanpa skrip: folder `extension`, bukan folder repo

Langkah:

1. Chrome: buka `chrome://extensions`. Brave: buka `brave://extensions`.
2. Nyalakan **Developer mode**.
3. Klik **Load unpacked**.
4. Pilih folder yang langsung berisi `manifest.json`.
5. Buka [x.com](https://x.com) dan muat ulang.

Untuk memperbarui ekstensi, jalankan skrip pasang lagi atau ganti isi folder itu, lalu di halaman ekstensi klik **Reload** pada kartu Sorsa Lens. Jangan hapus folder itu selama ekstensi masih dipakai.

Lencana menampilkan skor di samping handle. Jika akun tidak punya profil Sorsa, lencana menulis **no Sorsa**. Setelah pembaruan harian, buka popup lalu **Clear cache**. Jangan terbitkan ekstensi ke Chrome Web Store kecuali diminta.

## Mulai cepat

Ganti `sorsa-lens` dengan path binary Anda.

```bash
sorsa-lens lookup VitalikButerin --json
sorsa-lens batch handles.txt --format csv --out hasil.csv
sorsa-lens discover lookonchain --json
sorsa-lens harvest lookonchain --people-only --min-score 300 --target 500 --exclude sorsa_db.csv --exclude sorsa_new_300.csv
sorsa-lens filter-people harvested.csv --out people.csv
sorsa-lens snapshot handles.txt --out today.json
sorsa-lens diff yesterday.json today.json --json
```

`batch` membaca txt, csv, atau baris ekspor seperti `1. @roham | Score 2704 | ...`. Jika batch atau snapshot terputus pada hari UTC yang sama, jalankan perintah yang sama lagi. `--no-resume` memulai dari awal.

Panduan agen ada di [AGENTS.md](AGENTS.md).

## Refresh database harian

Untuk sekitar 450 akun, pakai `refresh-db`. Perintah ini memperbarui CSV di tempat, menulis atomik, dan menyimpan salinan terakhir di `<db>.last-good.csv`.

Kolom yang diharapkan: `rank,handle,name,score,tier,followers,tags,status_x,score_date,source,profile_url`. Kolom pengguna seperti `source`, `status_x`, dan `rank` tidak ditimpa. Jalur pengambilan ditulis di `score_source`. Skor API utuh ditulis di `score_raw`, dan `score` memakai 2 desimal.

Urutan:

1. Lewati baris yang `score_date`-nya sudah sama dengan pembaruan Sorsa hari ini.
2. Ambil skor saat ini dari `histories` seed berskor tinggi. Handle dicocokkan tanpa membedakan huruf besar-kecil. Tanggal peristiwa follow bukan tanggal skor. Jika satu seed tidak menambah akun database, harvest berhenti.
3. Akun yang belum terisi diambil dengan satu `GET /v1/accounts/search?query=<handle>`. Hasil hanya dipakai jika `screen_name` cocok persis.
4. Jika kena batas, skor lama dan `score_date` lama tetap ada, `fresh` menjadi `false`. Skor tidak dikosongkan dan tidak diisi `0`.

`refresh-db` selalu mulai tanpa login, dengan jeda 4,5 detik. Cookie akun hanya dipakai jika jalur tanpa login kena 429 atau sinyal batas. Jika jalur tanpa login pulih, CLI kembali ke jalur itu. Jika kedua jalur terbatas, CLI menunggu probe yang lebih dulu dan menjaga skor lama.

Probe jalur tanpa login mulai 30 menit, lalu 60 menit. Probe jalur akun bawaannya tiap jam. Probe ikut penjaga lonjakan.

```bash
sorsa-lens refresh-db db.csv
sorsa-lens status db.csv
sorsa-lens status db.csv --json
```

`status` menampilkan jalur yang dipakai, sejak kapan terbatas, waktu probe berikutnya, hitungan mundur, dan jumlah permintaan hari ini per jalur. Jumlah itu kumulatif untuk hari UTC dan tersimpan antar-jalan. Selama proses, CLI menulis checkpoint status dan baris progres.

Laporan ada di `db.csv.refresh.json`. Perkiraan pada jeda 4,5 detik, untuk sekitar 450 akun:

| Keadaan | Perkiraan |
| --- | --- |
| Semua baris sudah bertanggal hari ini | beberapa detik, sekitar 1–2 permintaan |
| Sebagian terisi harvest, sisanya search | sekitar 35–40 menit |

Jalankan setelah **00:30 UTC / 07:30 WIB**.

Linux cron, jam UTC:

```cron
30 0 * * * cd /home/you/sorsa && ./sorsa-lens-linux-x64 refresh-db db.csv
```

systemd: `OnCalendar=*-*-* 00:30:00 UTC`. Windows Task Scheduler: setiap hari 07:30 jika zona waktunya WIB, dan set **Start in** ke folder database. macOS launchd atau cron: 07:30 WIB atau 00:30 UTC.

Jika laporan masih punya `stale` di atas 0, jalankan perintah yang sama lagi. Jika satu putaran menyisakan akun belum segar tanpa kena batas laju, putaran berikutnya menunggu `--pass-cooldown-secs` (bawaan 60) dan berhenti setelah `--max-passes` (bawaan 3).

Jangan commit daftar akun asli. Uji memakai `cli/tests/fixtures/sample-db.csv`.

## Orang saja

`harvest --people-only`, `discover --people-only`, dan `filter-people` hanya menyimpan akun orang. Tag harus khusus tag orang, misalnya `Influencer`. Akun dengan tag Project, Media, NFT, atau tag non-orang lain dibuang. Akun tanpa tag dibuang kecuali namanya jelas nama orang. Handle di daftar tolak, akhiran organisasi, dan nama atau bio dengan sinyal merek juga dibuang. Yang ambigu dibuang. Jika kata merek hanya ada di handle, tag-nya tepat `Influencer`, dan nama tampilannya terlihat seperti orang, akun itu masuk `review_accounts.csv` dan tidak ikut output kecuali `--include-review`. Baris yang dibuang ditulis ke `dropped_accounts.csv` di samping output, dengan alasan.

`--target N` terus harvest dengan jeda yang sama sampai dapat N orang, atau sampai seed, budget, atau batas berhenti. Ringkasannya satu baris: kept, dropped, review, target, shortfall. `--exclude` bisa diulang dan tidak membedakan huruf besar-kecil. `--keywords` menambah kata merek. `--deny-handles` menambah handle ke daftar tolak bawaan. `--people-lookup` meminta data tambahan, dengan jeda biasa, untuk membaca kategori atau bio, termasuk pada `filter-people`.

## check, merge, harvest, status

```bash
sorsa-lens check hasil.csv --min-score 300
sorsa-lens check export.txt
sorsa-lens check export.txt --strict
sorsa-lens merge daftar-a.csv daftar-b.txt --out gabungan.csv
sorsa-lens harvest lookonchain --seeds-file seeds.txt --min-score 300 --out harvested.csv
sorsa-lens status db.csv --json
```

`check` membaca CSV, JSON, JSONL, snapshot, dan ekspor teks. Pada teks biasa, baris judul seperti `GABUNGAN` atau `Total` dan garis `=` atau `-` diabaikan. Yang diparse hanya baris bernomor `N. @handle | Skor X | ...`. Tanggal yang tidak ada di ekspor teks dilaporkan sebagai info `no date in source`, kecuali `--strict`.

`merge` membuang duplikat handle tanpa membedakan huruf besar-kecil, mengurutkan skor, dan menulis peringkat.

`harvest` mengambil akun yang sudah muncul di `histories` seed. Itu bukan penelusuran seluruh pengikut. Setiap seed kira-kira satu lookup plus satu `histories`.

## Kesegaran dan duplikat

- Setiap baris skor membawa `score_date` (`YYYY-MM-DD`), `age_days`, `score_source`, dan `fresh`.
- Tanggal yang hilang atau lebih tua dari `--max-age-days` (bawaan 14) dianggap basi.
- Bawaannya, baris basi ditulis ke `<out>.stale.*` dan handle ganda ke `<out>.duplicates.jsonl`. `--allow-stale` tetap menampilkan baris basi, dengan tanda.
- Jalan ulang di hari yang sama memakai skor tersimpan yang tanggalnya sudah hari ini. `--no-skip-fresh` memaksa ambil ulang.
- Pencocokan handle hanya `screen_name` yang tepat, tanpa membedakan huruf besar-kecil. Hasil suggest yang mirip diabaikan.

## Batas laju dan jeda

Ini pengamatan pada endpoint publik, bukan kuota resmi Sorsa:

- Lonjakan sekitar 51 permintaan dalam sekitar 30 detik memicu blok. Blok itu berlangsung lebih dari 25 menit dan hilang dalam sekitar 4 jam.
- Respons tidak membawa header rate-limit, retry, atau cache.
- 40 permintaan dengan jeda 1 per 3 detik berjalan tanpa blok.
- Karena itu `refresh-db` memakai jeda 4,5 detik (`--pace-ms 4500`), paling banyak 800 permintaan per jam, dan tidak lebih dari 10 permintaan dalam 30 detik, termasuk percobaan ulang.
- Perintah lain memakai `--concurrency 3` dan `--spacing-ms` minimal 150.
- `400` `please first login` berarti handle tidak ketemu, bukan blok.
- `400` `please buy premium for unlimit searches` adalah sinyal batas. Pada jalur login, `refresh-db` lalu memakai jalur tanpa login yang sudah diperlambat.

Jangan scrape X. Jangan menaikkan laju untuk mengejar batas. Tidak ada proxy atau rotasi IP.

## Getting your Sorsa cookie (manual)

Pakai hanya akun Sorsa Anda sendiri. CLI tidak login dan tidak menyimpan kata sandi. Satu akun pada satu waktu.

Aplikasi `app.sorsa.io` memanggil `https://api.sorsa.io` dengan `credentials: "include"`. Browser lalu mengirim header `Cookie` pada permintaan itu. Nama cookie sesi tidak tertulis di bundle publik, jadi salin **seluruh** nilai header `Cookie`. Jangan menebak nama cookie.

Chrome atau Brave:

1. Login di `https://app.sorsa.io`.
2. Tekan F12 untuk membuka DevTools.
3. Buka tab **Network**.
4. Muat ulang halaman.
5. Klik satu permintaan ke `api.sorsa.io`.
6. Buka **Headers**, lalu **Request Headers**.
7. Salin seluruh nilai `Cookie`.

Alternatif: buka popup ekstensi Sorsa Lens, lalu klik **Copy token for sorsa-lens**. Nilai itu tetap seluruh cookie sesi, bukan satu nama cookie yang ditebak.

## Saving it

Urutan yang dipakai CLI: `--auth-token`, lalu `SORSA_TOKEN`, lalu file token. Cara yang disarankan adalah file token.

1. `sorsa-lens auth set` meminta nilai cookie dengan input tersembunyi, atau membaca stdin. Nilai itu tidak ditampilkan. File disimpan mode 600 di Unix, dan hanya untuk pengguna Anda di Windows.

```bash
sorsa-lens auth set
sorsa-lens auth status
sorsa-lens auth clear
```

`auth status` menampilkan apakah token ada, dalam bentuk tersamar, lalu memanggil `GET /v1/users/me` sekali untuk melihat apakah cookie diterima.

2. File `.env` di folder kerja. Salin `.env.example` menjadi `.env`, lalu isi `SORSA_TOKEN` sendiri. CLI membaca `.env` jika file itu ada, dan tidak menimpa variabel lingkungan yang sudah ada. `.env` tidak masuk git.

3. Variabel lingkungan, hanya untuk sesi terminal itu:

Linux atau macOS:

```bash
export SORSA_TOKEN='PASTE_COOKIE_HERE'
```

Windows PowerShell:

```powershell
$env:SORSA_TOKEN = 'PASTE_COOKIE_HERE'
```

File token: Linux `~/.config/sorsa-lens/token`, macOS `~/Library/Application Support/sorsa-lens/token`, Windows `%APPDATA%\sorsa-lens\token`.

Jangan commit cookie. Jangan tempel cookie di chat, issue, atau log. Untuk mengganti cookie yang bocor, logout dari Sorsa, login lagi, lalu simpan cookie yang baru. `--auth-token` menaruh cookie di argumen proses, jadi jangan dipakai jika bisa dihindari.

Jika token kedaluwarsa, `refresh-db` kembali ke jalur tanpa login dan skor lama tetap ada.

Prompt untuk agen AI. Manusia yang menempel cookie. Agen tidak boleh meminta atau mencetak cookie:

```text
Siapkan cookie Sorsa untuk sorsa-lens.
1. Jika .env belum ada, salin .env.example menjadi .env. Biarkan SORSA_TOKEN kosong.
2. Jalankan: sorsa-lens auth set
3. Berhenti. Minta saya menempel cookie sendiri ke prompt tersembunyi itu.
4. Jangan minta cookie di chat. Jangan cetak, catat, atau ulangi cookie. Jangan taruh cookie di argumen perintah.
5. Setelah saya selesai, jalankan: sorsa-lens auth status
6. Laporkan hanya apakah token tersimpan dan apakah /v1/users/me menerimanya.
```

## Jika ada masalah

| Gejala | Yang dilakukan |
| --- | --- |
| `Manifest file is missing or unreadable` | Folder yang dipilih tidak berisi `manifest.json` secara langsung. Pilih `Downloads/Sorsa-Extension` atau folder `extension`, bukan folder induknya. |
| Lencana tidak muncul | Muat ulang tab X. Pastikan ekstensi dimuat dari folder yang langsung berisi `manifest.json`. |
| Skor ekstensi masih kemarin | Popup → **Clear cache**, setelah 07:00 WIB. |
| `refresh-db` masih `stale` | Baca `db.csv.status.json` dan `sorsa-lens status db.csv`. Jalankan lagi setelah probe atau pembaruan berikutnya. |
| Keluar kode 3 | Perintah selain `refresh-db` berhenti setelah 429/403 berulang. Tunggu, lalu jalankan perintah yang sama. Jangan langsung mengulang. `--wait-on-limit` membuat perintah itu menunggu. |
| Kode 4 | CLI ini tidak memakai kode keluar 4. Kuota akun dicatat di status, skor lama dipertahankan, dan `refresh-db` lanjut di jalur yang masih tersedia. Baca `sorsa-lens status db.csv --json`. |
| Snapshot tidak berganti | Jika `today.json.status.json` berisi `kept_last_good`, data hari ini belum siap. Jangan bandingkan dulu. |

| Kode | Arti |
| --- | --- |
| `0` | Berhasil. `no_profile` bukan kegagalan |
| `1` | Kesalahan pemakaian, ada `status: "error"`, snapshot hari ini tidak diterbitkan, atau `refresh-db` masih punya baris basi |
| `2` | Kesalahan argumen |
| `3` | Berhenti karena 429/403 berulang. `refresh-db` tidak memakai kode ini |

## Ketentuan Sorsa

Sorsa / TweetScout adalah layanan pihak ketiga. Proyek ini tidak berafiliasi dengan Sorsa. Baca [ketentuan Sorsa](https://api.sorsa.io/terms-of-service) sebelum memakai data atau menampilkan skor. Ketentuan itu melarang menghindari batas laju, dan meminta kredit seperti **Score by Sorsa** jika skor ditampilkan ke publik.

## Privasi ekstensi

Ekstensi meminta `storage`, akses ke `https://api.sorsa.io/*` dan `https://app.sorsa.io/*`, `cookies` untuk menyalin sesi atas permintaan Anda, dan `declarativeNetRequestWithHostAccess` agar permintaan ke API tidak membawa Origin ekstensi. Ekstensi tidak membaca isi tweet, tidak memakai `eval`, dan tidak mengirim data ke server selain Sorsa. Token yang disalin tetap di komputer ini.

## Lisensi

MIT. Lihat [LICENSE](LICENSE).
