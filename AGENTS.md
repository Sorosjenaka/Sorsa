# Sorsa Lens — agent guide

Canonical operating manual for AI agents. Use this file with zero extra context. Humans should read [README.md](README.md).

Sorsa Lens reads public Sorsa endpoints at `https://api.sorsa.io/v1`. Scores update once a day around 00:00 UTC (07:00 WIB). They are not real-time. Never invent a score, tag, follower count, or tier. If a field is missing, leave it empty and keep `status`.

## Hard rules

- Never ask for the Sorsa cookie in chat. Never print, log, commit, or repeat it. The human pastes it into `sorsa-lens auth set` or into `.env`.
- Do not log in to Sorsa or X. Do not bypass login, paywalls, or bot checks.
- Do not use proxies, IP rotation, or multi-account rotation. One account at a time.
- Do not raise concurrency or lower pacing to go faster.
- Keep last-good scores. Never blank a score or write `0` for a missing value.
- Run `refresh-db` after 00:30 UTC / 07:30 WIB.
- Match handles only by exact case-insensitive `screen_name`. Ignore fuzzy suggest hits and `twitter_account: true` placeholders.
- Do not call `api.sorsa.io/v3`. That API needs a key.
- Do not scrape X. Talk only to `api.sorsa.io`.
- Do not publish the Chrome extension unless the user asks.

## Task → command

| Task | Command |
| --- | --- |
| Install CLI on Windows | `powershell -ExecutionPolicy Bypass -File .\tools\install-windows.ps1` |
| Install CLI on macOS or Linux | `bash tools/install-unix.sh` |
| Load the extension | Open `brave://extensions` or `chrome://extensions`, enable Developer mode, Load unpacked, select the folder that directly contains `manifest.json` (`Downloads/Sorsa-Extension` or `extension/`) |
| Save the cookie | `sorsa-lens auth set` then stop and let the human paste the cookie into the hidden prompt |
| Check the cookie | `sorsa-lens auth status` |
| Delete the saved cookie | `sorsa-lens auth clear` |
| Daily database refresh | `sorsa-lens refresh-db db.csv` |
| Check a score file | `sorsa-lens check db.csv` |
| Merge score files | `sorsa-lens merge a.csv b.txt --out merged.csv` |
| Harvest from seeds | `sorsa-lens harvest lookonchain --seeds-file seeds.txt --out harvested.csv` |
| Harvest people only | `sorsa-lens harvest lookonchain --people-only --min-score 300 --target 500 --exclude sorsa_db.csv --exclude sorsa_new_300.csv` |
| Filter an existing file to people | `sorsa-lens filter-people harvested.csv --out people.csv` |
| Filter people using bios | `sorsa-lens filter-people harvested.csv --people-lookup --out people.csv` |
| Read refresh recovery state | `sorsa-lens status db.csv --json` |

Install scripts put the CLI on a user bin dir and copy the extension to `~/Downloads/Sorsa-Extension` with `manifest.json` at that folder root. They need no admin rights.

## Expected results

| Command | Success looks like | Exit |
| --- | --- | --- |
| `auth set` | `saved token file <path>`. Cookie is not printed. Unix token file mode is 600. | 0 |
| `auth status` | `token: set`, `masked: ******** (N chars)`, `users/me: accepted`. One request to `/v1/users/me`. | 0 |
| `auth clear` | `cleared token file` or `no token file` | 0 |
| `refresh-db db.csv` | `fresh N stale 0 ...`. Writes `db.csv`, `db.csv.refresh.json`, `db.csv.status.json`, `db.csv.last-good.csv`. | 0 if `stale` is 0, else 1 |
| `check db.csv` | `duplicates: 0`, `stale: 0`, `malformed: 0`, and no other hard failures | 0 if clean, else 1 |
| `status db.csv --json` | JSON with `path_in_use`, probe times, countdowns, `keyless_requests_today`, `account_requests_today` | 0 |

`refresh-db` success also means user columns such as `source`, `status_x`, and `rank` are unchanged, `score_source` holds the fetch path, `score_raw` holds the API score, and `score` is 2 decimals.

## Exit codes

| Code | Meaning | What to do |
| --- | --- | --- |
| `0` | Success. `no_profile` is not a failure. | Verify with `check` or `status --json`. |
| `1` | Usage/runtime error, a record has `status: "error"`, `check` found a hard failure, snapshot was not published, or `refresh-db` still has stale rows. | Read stderr and the status file. Do not invent scores. Re-run the same command after the cause is fixed. |
| `2` | Clap usage error. | Fix the arguments. Do not retry unchanged. |
| `3` | Rate-limit hard stop after repeated HTTP 429 or 403. Used by commands other than `refresh-db`. | Wait. Then re-run the same command. Do not loop immediately. `--wait-on-limit` makes those commands cool down instead of exiting 3. |
| `4` | Not emitted by this CLI. | Account quota is not an exit code. `refresh-db` records the limit in the status file, keeps last-good scores, and continues on a path that is still available. Read `sorsa-lens status db.csv --json`. |

## Verify success

Daily refresh is successful only when all of these are true:

1. `refresh-db` exit code is 0.
2. `db.csv.refresh.json` has `stale` equal to 0.
3. `sorsa-lens check db.csv` exits 0.
4. `sorsa-lens status db.csv --json` shows the path in use and does not require a probe right now, unless a limit is still cooling down and last-good rows were kept on purpose.

`status --json` fields: `path_in_use`, `keyless_blocked_since`, `keyless_next_probe_at`, `keyless_countdown_secs`, `account_limited_since`, `account_next_probe_at`, `account_countdown_secs`, `keyless_requests_today`, `account_requests_today`, `requests_day`, `progress`.

## File locations

| File | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Token | `%APPDATA%\sorsa-lens\token` | `~/Library/Application Support/sorsa-lens/token` | `~/.config/sorsa-lens/token` |
| Id cache | `%LOCALAPPDATA%\sorsa-lens\handle-ids.json` | `~/Library/Application Support/sorsa-lens/handle-ids.json` | `~/.local/share/sorsa-lens/handle-ids.json` |
| Refresh status | `<db>.status.json` next to the CSV | same | same |
| Refresh report | `<db>.refresh.json` | same | same |
| Last good DB | `<db>.last-good.csv` | same | same |
| Lookup status | `sorsa-lens.status.json` next to the id cache | same | same |
| Batch status | `<file>.status.json` | same | same |
| Snapshot status | `<out>.status.json` | same | same |

`SORSA_TOKEN_FILE` overrides the token path. `SORSA_CACHE_PATH` or `--cache` overrides the cache path. If `.sorsa-lens-cache/handle-ids.json` already exists in the working directory, that legacy cache is used.

Credential precedence: `--auth-token` > `SORSA_TOKEN` > token file. A `.env` file in the current directory is loaded only for variables that are not already set.

## Cookie

The logged-in app calls `https://api.sorsa.io` with `credentials: "include"`. The browser sends the `Cookie` header. The session cookie name is not in the public bundle. Copy the full `Cookie` value. Do not invent a cookie name.

`GET /v1/users/me` without a cookie returns `401` `Cookie is missing`.

`refresh-db` starts keyless even when a cookie is saved. The cookie is used only after keyless hits a 429 or limit signal.

## refresh-db

```bash
sorsa-lens refresh-db db.csv
```

Defaults: concurrency 1, `--pace-ms 4500`, `--hourly-budget 800`, burst guard 10 requests / 30 seconds, `--cooldown-secs 1800` then 3600, `--deadline-secs 21600`, `--seeds 12`, `--max-passes 3`, `--pass-cooldown-secs 60`.

Order: skip rows already fresh for today's update; harvest current scores from seed histories; search remaining handles; on a limit keep last-good and cool down. `refresh-db` does not exit 3.

About 450 accounts at 4.5 seconds per request takes about 35–40 minutes. A same-day rerun is about 1–2 requests.

## Other commands

```bash
sorsa-lens lookup VitalikButerin --json
sorsa-lens batch handles.txt --format csv --out out.csv
sorsa-lens discover lookonchain --json
sorsa-lens snapshot handles.txt --out today.json
sorsa-lens diff yesterday.json today.json --json
sorsa-lens check export.txt
sorsa-lens merge a.csv b.txt --out merged.csv
sorsa-lens harvest lookonchain --min-score 300 --out harvested.csv
sorsa-lens harvest lookonchain --people-only --min-score 300 --target 500 --exclude sorsa_db.csv --exclude sorsa_new_300.csv
sorsa-lens filter-people harvested.csv --out people.csv
sorsa-lens status db.csv --json
```

`lookup` / `batch` / `snapshot` defaults: `--concurrency 3`, `--spacing-ms` at least 150 on the live host. After 6 consecutive 429/403 responses those commands exit 3 unless `--wait-on-limit` is set.

`--people-only` keeps accounts whose tags are exclusively person tags such as `Influencer`. It drops project, media, and other non-person tags, untagged accounts whose name is not clearly personal, deny-listed handles, org suffixes, and names or bios with brand signals. Ambiguous accounts are excluded. A brand keyword only in a personal Influencer handle goes to `review_accounts.csv` and stays out of the kept file unless `--include-review` is set. Dropped rows go to `dropped_accounts.csv` next to the output. `--target N` keeps harvesting until N people are found or the seed list, budget, or limit stops the run, then prints one summary: kept, dropped, review, target, shortfall. `--exclude` is repeatable and case-insensitive. `--keywords` adds brand words to the built-in list. `--deny-handles` adds handles to the built-in deny list. `--people-lookup` is the opt-in path that spends extra paced requests to read category or bio, including on `filter-people`.

`check` ignores plain-text title lines and `=` / `-` separators. A missing date in a plain-text export is `no date in source` info unless `--strict`.

Missing numbers stay `null` in JSON and empty in CSV. Do not round API numbers when comparing. Tiers use the raw score: Unknown `<100`, Noted `<500`, Credible `<1000`, Significant `<2000`, Supreme `>=2000`.

## Public API

- `GET https://api.sorsa.io/v1/accounts/suggest?query=<username>`
- `GET https://api.sorsa.io/v1/accounts/search?query=<username>`
- `GET https://api.sorsa.io/v1/accounts/<id>`
- `GET https://api.sorsa.io/v1/accounts/<id>/histories`
- `GET https://api.sorsa.io/v1/users/me` (cookie check only)

`400` `please first login` means the handle was not found. `400` `please buy premium for unlimit searches` is a limit signal.
