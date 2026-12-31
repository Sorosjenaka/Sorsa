# Sorsa Lens — agent guide

This file is the complete operating manual for `sorsa-lens`. Use it with zero extra context.

Sorsa Lens reads **public, unauthenticated** Sorsa endpoints. Scores update **once a day around 00:00 UTC (07:00 WIB)**. They are not real-time.

Never invent a score, tag, or follower count. If a field is missing, leave it empty and keep the `status` field.

## Install

Prebuilt binaries are published on GitHub Releases for Windows x64, macOS Apple Silicon, macOS Intel, and Linux x64. Rust is not required for those builds.

Windows PowerShell:

```powershell
# Download sorsa-lens-windows-x64.exe from the latest GitHub Release, then:
.\sorsa-lens-windows-x64.exe --help
```

macOS Terminal:

```bash
# Apple Silicon: sorsa-lens-macos-arm64
# Intel: sorsa-lens-macos-x64
chmod +x ./sorsa-lens-macos-arm64
xattr -d com.apple.quarantine ./sorsa-lens-macos-arm64
./sorsa-lens-macos-arm64 --help
```

Unsigned macOS binaries are quarantined by Gatekeeper after download. `xattr -d com.apple.quarantine` clears that flag. If macOS still blocks the binary, allow it in System Settings → Privacy & Security.

Linux:

```bash
chmod +x ./sorsa-lens-linux-x64
./sorsa-lens-linux-x64 --help
```

Build from source if needed:

```powershell
cd cli
cargo build --release
.\target\release\sorsa-lens.exe --help
```

```bash
cd cli
cargo build --release
./target/release/sorsa-lens --help
```

The binary is `sorsa-lens` (`sorsa-lens.exe` on Windows).

## Global flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--json` | off | Pretty JSON |
| `--jsonl` | off | One JSON object per line |
| `--concurrency` | `3` | In-flight HTTP requests |
| `--spacing-ms` | `150` | Minimum gap between request starts |
| `--cache PATH` | user data dir, or existing `.sorsa-lens-cache/handle-ids.json` | Persistent handle-to-id cache |
| `--no-cache` | off | Disable the id cache |
| `--slow` | off | Original suggest+account+histories path |
| `--stats` | off | Print request counts to stderr |
| `--max-age-days` | `14` | Scores older than this are stale |
| `--allow-stale` | off | Keep stale rows in the main output, still flagged |
| `--budget N` | off | Stop after N HTTP requests and save progress |
| `--wait-on-limit` | off | Cool down and resume after a rate-limit stop. Default remains exit 3 |
| `--no-skip-fresh` | off | Refetch even when today's score is already stored |
| `--auth-token` | off | Session `Cookie` value. Prefer `SORSA_TOKEN` or the token file. Never log it. |

`--jsonl` wins over `--json`. Without either flag, `lookup` prints a table and `batch` uses `--format` (default `csv`).

On the live `api.sorsa.io` host, `--spacing-ms` cannot go below 150.

## Commands

### `lookup <handle>...`

Exact, case-insensitive `screen_name` match only. Fuzzy suggest hits are ignored.

```bash
sorsa-lens lookup VitalikButerin --json
sorsa-lens lookup VitalikButerin lookonchain roham --jsonl
```

Lookup record schema:

```json
{
  "handle": "VitalikButerin",
  "status": "ok",
  "id": "b74d75bf-8095-4f2d-bb7e-c0f9c82d61df",
  "screen_name": "VitalikButerin",
  "name": "vitalik.eth",
  "category": "influencer",
  "tags": ["Influencer"],
  "score_value": 5230.5547,
  "score_delta": 1.3061551,
  "followers": 7887845,
  "friends": 557,
  "tweets": 22302,
  "register_date": 1304870583,
  "data_date": "2026-12-31",
  "score_date": "2026-12-31",
  "age_days": 0,
  "score_source": "lookup",
  "fresh": true,
  "tier": "Supreme",
  "profile_url": "https://app.sorsa.io/profile/VitalikButerin"
}
```

`status` values:

| status | Meaning |
| --- | --- |
| `ok` | Exact Sorsa profile with a score |
| `no_score` | Exact profile, but `score_value` missing |
| `no_profile` | No exact match, or `twitter_account: true` placeholder |
| `invalid_handle` | Not a usable X handle |
| `error` | Request failed; see `error` |

Missing numeric fields are `null` in JSON and empty in CSV. Do not fill them with `0`.

`score_value`, `score_delta`, and other numbers are copied from the API JSON. Do not round them when comparing.

Tiers use the **raw** score: Unknown `<100`, Noted `<500`, Credible `<1000`, Significant `<2000`, Supreme `>=2000`.

### `batch <file>`

Reads `.txt` or `.csv`. Also parses export lines such as:

```text
1. @roham | Score 2704 | X: https://x.com/roham | Sorsa: https://app.sorsa.io/profile/roham
```

```bash
sorsa-lens batch handles.txt --format csv --out out.csv
sorsa-lens batch handles.csv --format json --out out.json
sorsa-lens batch handles.txt --format xlsx --out out.xlsx
sorsa-lens batch handles.txt --jsonl
```

Resume: by default the CLI writes `<out>.progress.jsonl` (or `<file>.progress.jsonl`) and skips same-day successful handles still in the input. Error rows are retried. Handles removed from the input are dropped. Re-run the same command on the same UTC day to continue an interrupted batch. A finished batch deletes the progress file so the next run fetches fresh data. Progress from a previous UTC day is discarded. `--no-resume` starts over and replaces the progress file. `--progress PATH` sets the progress file.

### `discover <seed>`

Looks up the seed, then reads `GET /v1/accounts/<id>/histories`.

Sources, in order:

1. `followers[].followers[]` → `recent_follower`
2. `feeds[].follows[]` → `feed_follow`
3. `feeds[].unfollows[]` → `feed_unfollow`

```bash
sorsa-lens discover lookonchain --json
sorsa-lens discover lookonchain --enrich --jsonl
```

Without `--enrich`, each hit has `handle`, `screen_name`, `name`, `score_value`, `followers_value`, `tags`, `source`, `seen_date` as returned by histories. With `--enrich`, each discovered handle is looked up again and the output is lookup records.

Discover only returns accounts that already appear in that histories payload. It is not a full follower crawl.

### `snapshot <file> --out <snapshot.json>`

Looks up every handle in the file and writes:

```json
{
  "fetched_at": "2026-12-31T14:00:00Z",
  "data_date": "2026-12-31",
  "accounts": [ { "...lookup record..." } ]
}
```

```bash
sorsa-lens snapshot handles.txt --out today.json
```

Snapshot resume works like `batch`: same-day progress is reused, `--progress PATH` and `--no-resume` are supported.

A snapshot replaces `--out` only when every handle finished without `status: "error"` and `data_date` is today's UTC date. If today's data is unavailable, a hard stop happens, or the run is incomplete, the previous `--out` file is left untouched and `today.json.status.json` records `kept_last_good` plus the reason. If no previous snapshot exists, the incomplete payload is written to `today.json.incomplete.json`.

Score-emitting commands annotate every row with `score_date` (`YYYY-MM-DD`), `age_days`, `score_source` (`lookup` or `discover_histories`), and `fresh`. Missing dates are stale. By default, stale rows are written to `<out>.stale.*` and duplicate handles to `<out>.duplicates.jsonl`. A same-day rerun reuses a stored score whose date is today's UTC update, so that rerun can cost about 0 requests. `--no-skip-fresh` turns that off.

### `check <file>...`

Reads CSV, JSON, JSONL, snapshots, and export lines such as `1. @garyvee | Skor 4416 | Influencer | aktif`. Plain-text checks ignore title lines such as `GABUNGAN` or `Total` and separator lines of `=` or `-`, and parse only numbered `N. @handle | Skor X | ...` lines. A missing date in that plain-text export is reported as `no date in source` info, unless `--strict` is set. Reports duplicates, stale rows, scores below `--min-score`, missing fields, and malformed handles. Exit code 1 if any hard failure remains. `--recheck N` looks up N stored handles and flags score drift beyond `--drift-tolerance` (default 0.01).

### `merge <file>...`

Combines score files, drops stale rows unless `--allow-stale`, dedupes by handle, sorts by score descending, and writes rank. CSV/XLSX include `score` rounded to 2 decimals for display and `score_raw` copied exactly.

### `harvest`

```bash
sorsa-lens harvest lookonchain --seeds-file seeds.txt --min-score 300 --out harvested.csv
sorsa-lens harvest --from-previous harvested.csv --max-seeds 10 --json
```

Each seed costs about one lookup plus one `histories` call. Hits keep the histories score and `seen_date`. This is not a full follower crawl.

### `refresh-db <db.csv>`

Updates a database CSV in place. Expected columns: `rank,handle,name,score,tier,followers,tags,status_x,score_date,source,profile_url`. The command also writes `fresh`.

Fallback chain:

1. Skip a row whose `score_date` is already today's Sorsa update.
2. Harvest current scores from `histories` of the highest-scoring seeds in the DB. Match handles case-insensitively after stripping `@`. The follower or feed event date is not the score date; the run stamps `score_date` from `histories[0].date`. Stop harvesting after a seed adds no new DB rows. Write the fetch path to `score_source` and leave user columns such as `source`, `status_x`, and `rank` unchanged. Write the API score to `score_raw` and a 2-decimal value to `score`.
The logged-in web app calls `https://api.sorsa.io/v1` with cookies (`credentials: "include"`). When cookies are passed explicitly, the app sets the `Cookie` header. The public bundle does not send `Authorization: Bearer` on Sorsa API calls. `GET /v1/users/me` without a cookie returns `401` `Cookie is missing`. The session cookie name is not present in the public bundle, so the CLI sends the full Cookie value from `--auth-token`, `SORSA_TOKEN`, or the token file. Prefer `sorsa-lens auth set`. The human pastes the cookie. Do not ask for the cookie in chat, and do not print it. `sorsa-lens auth status` masks the value and checks `GET /v1/users/me` once. `sorsa-lens auth clear` deletes the token file. A `.env` file in the current directory is loaded without overriding real environment variables. Token file: Linux `~/.config/sorsa-lens/token`, macOS `~/Library/Application Support/sorsa-lens/token`, Windows `%APPDATA%\sorsa-lens\token`. Unix mode must be 600. One account at a time. No account rotation.

`refresh-db` starts on the paced keyless path even when a token is present. The account cookie is used only after keyless hits a 429 or limit signal. A keyless block records `keyless_blocked_since` and `keyless_next_probe_at`, starting at 30 minutes, then 60, capped. At that time the CLI sends one probe request. A successful probe switches back to keyless. An account quota or limit records `account_limited_since` and `account_next_probe_at`, default one hour, or a reset time if the API ever states one. If both paths are limited, the CLI waits for the earlier probe, keeps last-good scores, and does not hammer. Probes count toward the burst guard. `sorsa-lens status db.csv` prints the path in use, blocked times, next probes, countdowns, and requests used today per path. `status --json` prints the same state as JSON. Request totals are cumulative for the UTC day and persist across runs.

3. Look up each remaining handle with `GET /v1/accounts/search?query=<handle>`. That call returns the current score and no date. The score date comes from one `histories` call per run and is written to `score_date` with `score_source` `search`. Keep the row only when `screen_name` matches the handle exactly, case-insensitive.
4. On a rate limit, keep the last-good score and old `score_date`, set `fresh` to false, cool down, and retry. Never blank a score or write `0`.

Defaults: concurrency 1, `--pace-ms 4500`, `--hourly-budget 800`, `--cooldown-secs 1800` then 3600, `--cooldown-cap-secs 3600`, `--deadline-secs 21600`, `--seeds 12`, `--max-passes 3`, `--pass-cooldown-secs 60`. If a pass leaves accounts unfresh and no rate limit occurred, the next pass waits for the pass cooldown and stops at the max pass count. During a run the status JSON is checkpointed and a progress line is logged. A hard burst guard allows at most 10 requests in any 30 seconds, including retries. On the live host that guard is always on. `refresh-db` does not exit 3. It writes `<db>.refresh.json` with `fresh`, `stale`, `requests`, and `http_429`, and keeps `<db>.last-good.csv`.

Observed public-endpoint behavior, not a published quota: a burst of about 51 requests in about 30 seconds triggered a block that lasted more than 25 minutes and cleared within about 4 hours. Responses had no rate-limit, retry, or cache headers. 40 requests at 1 per 3 seconds were fine. `400` `please first login` means the handle was not found. `400` `please buy premium for unlimit searches` is a limit signal.

For about 450 accounts at 4.5 seconds per request, expect about 35–40 minutes. A same-day rerun is a date check, about 1–2 requests. Run after 00:30 UTC / 07:30 WIB. Do not commit a real account list; tests use `cli/tests/fixtures/sample-db.csv`.

Batch without `--out` writes `<file>.status.json`. Lookup writes `sorsa-lens.status.json` next to the id cache, so parallel runs do not share one status file.

### `status [db.csv]`

Reads `<db>.status.json` or `sorsa-lens.status.json` and prints the recovery state. It does not call Sorsa.

### `diff <old> <new>`

Compares two snapshots (or two JSON arrays of lookup records).

```bash
sorsa-lens diff yesterday.json today.json --json
```

Diff schema:

```json
{
  "gained_influencer": ["alice"],
  "lost_influencer": ["bob"],
  "newly_scored": ["carol"],
  "rose_tier": [{ "handle": "alice", "from": "Unknown", "to": "Noted", "old_score": 90.0, "new_score": 120.0 }],
  "fell_tier": [{ "handle": "bob", "from": "Significant", "to": "Credible", "old_score": 1500.0, "new_score": 900.0 }],
  "disappeared": ["dave"]
}
```

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success. `no_profile` is not a failure. |
| `1` | Usage/runtime error, or at least one record has `status: "error"` |
| `2` | Clap usage error |
| `3` | Hard stop after repeated HTTP 429 or 403. `refresh-db` does not use this code; it cools down and resumes. `--wait-on-limit` does the same for other commands. |

## Rate-limit etiquette

- Keep `--concurrency` at 3 unless the user asks otherwise.
- Keep `--spacing-ms` at 150 or higher. The live client enforces that floor.
- The client honors `Retry-After`, retries 429/403/5xx/timeouts/malformed JSON with backoff, slows down after 429/403, and recovers spacing gradually after successes.
- After 6 consecutive 429/403 responses it stops with exit code 3. Wait, then resume. Do not loop immediately.
- Known handles skip `suggest` and use the cached Sorsa id. The id is rechecked on `GET /v1/accounts/<id>`; a 404, invalid id, or `screen_name` mismatch falls back to `suggest`.
- `histories` is fetched once per run to read the shared daily `data_date`, unless `--slow` is set or `score_delta` is missing on the account payload.
- A warm daily refresh of N known handles is about N+1 HTTP calls. A cold run is about 2N+1. The original path was 3N.
- Do not scrape X. This CLI talks only to `api.sorsa.io`.

## Daily refresh

- Sorsa score date is the newest `histories[0].date`, usually `YYYY-MM-DDT00:00:00Z`. Output dates are normalized to `YYYY-MM-DD`. Live checks on 2026-12-31 showed the same date across sampled accounts.
- After 00:00 UTC, yesterday's snapshot is stale.
- Refresh the ~450-account database with `refresh-db db.csv` after 00:30 UTC / 07:30 WIB.
- Keep the id cache between daily runs. Default cache path: Windows `%LOCALAPPDATA%\sorsa-lens\handle-ids.json`, macOS `~/Library/Application Support/sorsa-lens/handle-ids.json`, Linux `~/.local/share/sorsa-lens/handle-ids.json`. If a legacy `.sorsa-lens-cache/handle-ids.json` already exists in the working directory, that file is used instead. `SORSA_CACHE_PATH` or `--cache` overrides both.
- Schedule the daily snapshot after 00:00 UTC / 07:00 WIB. Set the scheduler working directory to the folder that holds `handles.txt` and the snapshot files.
- Windows Task Scheduler: run `sorsa-lens.exe snapshot handles.txt --out today.json` daily at 07:15, start-in the data folder.
- macOS: a `launchd` agent or cron job at 07:15 local time if the Mac is on WIB, otherwise 00:15 UTC.
- Linux: cron `15 0 * * *` UTC, or a systemd timer with `OnCalendar=*-*-* 00:15:00 UTC`.
- Delete the cache file only if you need to rediscover every id.
- For a daily diff: snapshot after 07:00 WIB, then `diff` against the previous snapshot. If `today.json.status.json` says `kept_last_good`, do not treat yesterday's file as today's data.
- Output, cache, and rewritten progress files are written atomically. A truncated progress line is dropped and the run continues.

## Recipes

### Check a list and return active influencers above 300

```bash
sorsa-lens batch handles.txt --json > out.json
```

Then keep records where `status == "ok"`, `tags` contains `Influencer` (case-insensitive), and `score_value > 300`.

PowerShell:

```powershell
.\target\release\sorsa-lens.exe batch .\handles.txt --json |
  ConvertFrom-Json |
  Where-Object { $_.status -eq 'ok' -and $_.tags -contains 'Influencer' -and $_.score_value -gt 300 }
```

### Daily diff

```bash
sorsa-lens snapshot handles.txt --out yesterday.json
# wait until after the next 00:00 UTC update
sorsa-lens snapshot handles.txt --out today.json
sorsa-lens diff yesterday.json today.json --json
```

Report `gained_influencer`, `lost_influencer`, `newly_scored`, `rose_tier`, `fell_tier`, and `disappeared`.

### Discover then keep scored accounts

```bash
sorsa-lens discover lookonchain --enrich --jsonl
```

Drop rows whose lookup `status` is not `ok`.

## Public API used

- `GET https://api.sorsa.io/v1/accounts/suggest?query=<username>`
- `GET https://api.sorsa.io/v1/accounts/search?query=<username>`
- `GET https://api.sorsa.io/v1/accounts/<id>`
- `GET https://api.sorsa.io/v1/accounts/<id>/histories`

Use only an exact case-insensitive `screen_name` match. Ignore `twitter_account: true` placeholders.

Do not call `api.sorsa.io/v3`. That API needs a key.

## What not to do

- Do not log in to Sorsa or X.
- Do not bypass login, paywalls, or bot checks.
- Do not use API keys, cookies, or session tokens.
- Do not raise concurrency to scrape faster.
- Do not invent missing scores, tags, or tiers.
- Do not treat fuzzy suggest results as a match.
- Do not claim scores are real-time.
- Do not log, commit, or write the session token into status files.
- Do not rotate accounts or store more than one session.
- Do not publish the Chrome extension to the Web Store unless the user asks.
