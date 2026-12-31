# Sorsa Lens — agent guide

This file is the complete operating manual for `sorsa-lens`. Use it with zero extra context.

Sorsa Lens reads **public, unauthenticated** Sorsa endpoints. Scores update **once a day around 00:00 UTC (07:00 WIB)**. They are not real-time.

Never invent a score, tag, or follower count. If a field is missing, leave it empty and keep the `status` field.

## Install

Windows 11 (MSVC):

```powershell
# Install Rust from https://rustup.rs/ if needed, then:
cd cli
cargo build --release
.\target\release\sorsa-lens.exe --help
```

Linux/macOS:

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

`--jsonl` wins over `--json`. Without either flag, `lookup` prints a table and `batch` uses `--format` (default `csv`).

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
  "data_date": "2026-12-31T00:00:00Z",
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
  "data_date": "2026-12-31T00:00:00Z",
  "accounts": [ { "...lookup record..." } ]
}
```

```bash
sorsa-lens snapshot handles.txt --out today.json
```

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
| `3` | Hard stop after repeated HTTP 429 or 403 |

## Rate-limit etiquette

- Keep `--concurrency` at 3 unless the user asks otherwise.
- Keep `--spacing-ms` at 150 or higher.
- The client retries 429/403 with backoff.
- After 6 consecutive 429/403 responses it stops with exit code 3. Wait, then resume. Do not loop immediately.
- One lookup is 2–3 HTTP calls (suggest, account, histories). A 100-handle batch is a few hundred calls. Spread large jobs.
- Do not scrape X. This CLI talks only to `api.sorsa.io`.

## Daily refresh

- Sorsa score date is the newest `histories[0].date`, usually `YYYY-MM-DDT00:00:00Z`.
- After 00:00 UTC, yesterday's snapshot is stale.
- For a daily diff: snapshot after 07:00 WIB, then `diff` against the previous snapshot.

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
- Do not publish the Chrome extension to the Web Store unless the user asks.
