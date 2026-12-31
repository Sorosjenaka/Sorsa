# Prompt siap tempel untuk agen

Salin salah satu blok di bawah ke agen Anda. Ganti nama berkas jika perlu.

## Cek daftar akun

```text
Pakai CLI Sorsa Lens di folder cli. Jangan login ke X atau Sorsa. Jangan mengarang skor.

1. cargo build --release
2. Jalankan: sorsa-lens batch handles.txt --json
3. Kembalikan hanya akun dengan status "ok", tag Influencer, dan score_value di atas 300.
4. Untuk setiap akun tulis handle, score_value persis dari API, score_delta, tags, dan tier.
5. Jika status no_profile, tulis "tidak ada profil Sorsa". Jika field kosong, biarkan kosong.
6. Jangan menaikkan concurrency di atas 3.
```

## Diff harian

```text
Pakai sorsa-lens. Skor Sorsa update sekali sehari sekitar 00:00 UTC / 07:00 WIB, bukan real-time.

1. Jika belum ada snapshot kemarin, buat dulu:
   sorsa-lens snapshot handles.txt --out yesterday.json
2. Setelah update harian, buat snapshot baru:
   sorsa-lens snapshot handles.txt --out today.json --stats
3. Jika muncul today.json.status.json dengan status kept_last_good, jangan diff. Data hari ini belum tersedia atau run terputus. Pertahankan snapshot lama.
4. Bandingkan hanya jika snapshot baru tertulis:
   sorsa-lens diff yesterday.json today.json --json
5. Laporkan akun yang mendapat atau kehilangan tag Influencer, yang baru punya skor, yang naik atau turun tingkat, dan yang hilang dari Sorsa.
6. Jangan mengarang nilai. Pakai angka dari JSON apa adanya.
7. Jika kena exit code 3, berhenti, tunggu, lalu jalankan perintah snapshot yang sama untuk resume. Jangan menaikkan concurrency.
```

## Temukan akun baru dari satu seed

```text
Jalankan: sorsa-lens discover <seed> --enrich --jsonl
Seed contoh: lookonchain

Dari hasil itu, daftar handle baru yang status-nya ok. Sertakan score_value, tags, dan sumber (recent_follower / feed_follow).
Jangan crawl X. Jangan login. Jika kena exit code 3, berhenti dan laporkan rate limit.
```

## Refresh database harian

```text
Pakai sorsa-lens refresh-db db.csv. Jangan login. Jangan mengarang skor. Jangan pakai proxy.

1. Jalankan setelah 00:30 UTC / 07:30 WIB.
2. Baca db.csv.refresh.json.
3. Laporkan fresh, stale, requests, dan http_429.
4. Jika stale > 0, skor lama harus masih ada di CSV. Jangan anggap baris itu kosong atau 0.
5. Jangan menaikkan laju permintaan. refresh-db sudah menunggu sendiri saat kena batas laju.
```

## Lookup cepat beberapa handle

```text
Jalankan: sorsa-lens lookup VitalikButerin lookonchain garyvee roham --jsonl
Bandingkan score_value dengan yang Anda laporkan. Harus sama persis dengan output CLI.
Jika handle tidak ketemu secara exact match, status harus no_profile.
```
