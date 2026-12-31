use anyhow::{Context, Result};
use chrono::Utc;
use clap::{Parser, Subcommand};
use sorsa_lens::api::{is_budget_stop, is_hard_stop, ApiClient, ApiError, LookupPath};
use sorsa_lens::audit::{check_rows, load_score_file, merge_rows, score_drift};
use sorsa_lens::batch::{
    append_progress, default_progress_path, finish_progress, pending_handles, prepare_resume,
    records_in_input_order,
};
use sorsa_lens::cache::{default_cache_path, IdCache};
use sorsa_lens::freshness::{
    annotate_discover, annotate_lookup, dedupe_discover, dedupe_lookups, split_stale_discover,
    split_stale_lookups, DEFAULT_MAX_AGE_DAYS,
};
use sorsa_lens::fsutil::with_suffix;
use sorsa_lens::models::{DuplicateDrop, LookupRecord, Snapshot, SnapshotStatus};
use sorsa_lens::output::{write_diff, write_discover, write_lookups, write_merged, Format};
use sorsa_lens::parse::parse_handles_from_text;
use sorsa_lens::refresh::RefreshOptions;
use sorsa_lens::scores::ScoreStore;
use sorsa_lens::snapshot::{
    diff_snapshots, load_snapshot, snapshot_incomplete_path, snapshot_ready_to_publish,
    snapshot_status_path, write_snapshot_status,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::JoinSet;

#[derive(Parser, Debug)]
#[command(name = "sorsa-lens", version, about = "Public Sorsa score toolkit")]
struct Cli {
    /// Concurrent requests (default 3)
    #[arg(long, global = true, default_value_t = 3)]
    concurrency: usize,
    /// Minimum spacing between request starts, in milliseconds
    #[arg(long, global = true, default_value_t = 150)]
    spacing_ms: u64,
    /// Print JSON instead of a table
    #[arg(long, global = true)]
    json: bool,
    /// Print JSON Lines
    #[arg(long, global = true)]
    jsonl: bool,
    /// Handle-to-id cache path
    #[arg(long, global = true)]
    cache: Option<PathBuf>,
    /// Disable the persistent handle-to-id cache
    #[arg(long, global = true)]
    no_cache: bool,
    /// Use the original suggest+account+histories path for every handle
    #[arg(long, global = true)]
    slow: bool,
    /// Print request counts to stderr
    #[arg(long, global = true)]
    stats: bool,
    /// Drop scores older than this many days
    #[arg(long, global = true, default_value_t = DEFAULT_MAX_AGE_DAYS)]
    max_age_days: i64,
    /// Keep stale rows in the main output, still flagged
    #[arg(long, global = true)]
    allow_stale: bool,
    /// Stop after this many HTTP requests and save progress
    #[arg(long, global = true)]
    budget: Option<u64>,
    /// On a rate-limit hard stop, cool down and resume instead of exiting 3
    #[arg(long, global = true)]
    wait_on_limit: bool,
    /// Maximum seconds to spend waiting on rate limits
    #[arg(long, global = true, default_value_t = 7200)]
    max_wait_secs: u64,
    /// Refetch scores even when today's score is already stored
    #[arg(long, global = true)]
    no_skip_fresh: bool,
    /// Session Cookie value copied from a logged-in app.sorsa.io request. Prefer SORSA_TOKEN or the token file.
    #[arg(long, global = true)]
    auth_token: Option<String>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Look up one or more handles
    Lookup { handles: Vec<String> },
    /// Look up handles from a txt or csv file
    Batch {
        file: PathBuf,
        #[arg(long, default_value = "csv")]
        format: String,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        progress: Option<PathBuf>,
        #[arg(long)]
        no_resume: bool,
    },
    /// Discover accounts from a seed handle's recent followers and feeds
    Discover {
        seed: String,
        #[arg(long)]
        enrich: bool,
        #[arg(long)]
        min_score: Option<f64>,
        /// Keep only individual people
        #[arg(long)]
        people_only: bool,
        /// Extra brand/org keywords, one per line
        #[arg(long)]
        keywords: Option<PathBuf>,
        /// Handle lists to exclude. Repeatable.
        #[arg(long = "exclude")]
        exclude: Vec<PathBuf>,
        /// Look up each candidate to read category or bio. Uses the normal pacing.
        #[arg(long)]
        people_lookup: bool,
        /// Extra non-person handles, one per line
        #[arg(long)]
        deny_handles: Option<PathBuf>,
        /// Keep review rows in the main output
        #[arg(long)]
        include_review: bool,
    },
    /// Collect scored accounts from the histories of many seeds
    ///
    /// Example: sorsa-lens harvest lookonchain --people-only --min-score 300 --target 500 --exclude sorsa_db.csv --exclude sorsa_new_300.csv
    Harvest {
        /// Seed handles
        seeds: Vec<String>,
        /// File of seed handles
        #[arg(long)]
        seeds_file: Option<PathBuf>,
        /// Use high scorers from a previous harvest or score file as seeds
        #[arg(long)]
        from_previous: Option<PathBuf>,
        #[arg(long)]
        min_score: Option<f64>,
        #[arg(long, default_value_t = 20)]
        max_seeds: usize,
        #[arg(long, default_value = "csv")]
        format: String,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Keep only individual people
        #[arg(long)]
        people_only: bool,
        /// Stop after this many eligible people
        #[arg(long)]
        target: Option<usize>,
        /// Extra brand/org keywords, one per line
        #[arg(long)]
        keywords: Option<PathBuf>,
        /// Handle lists to exclude. Repeatable.
        #[arg(long = "exclude")]
        exclude: Vec<PathBuf>,
        /// Look up each candidate to read category or bio. Uses the normal pacing.
        #[arg(long)]
        people_lookup: bool,
        /// Extra non-person handles, one per line
        #[arg(long)]
        deny_handles: Option<PathBuf>,
        /// Keep review rows in the main output
        #[arg(long)]
        include_review: bool,
    },
    /// Keep only individual people from an existing score file
    FilterPeople {
        input: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        min_score: Option<f64>,
        #[arg(long)]
        keywords: Option<PathBuf>,
        #[arg(long = "exclude")]
        exclude: Vec<PathBuf>,
        #[arg(long, default_value = "csv")]
        format: String,
        /// Look up each row to read category or bio. Uses the normal pacing.
        #[arg(long)]
        people_lookup: bool,
        /// Extra non-person handles, one per line
        #[arg(long)]
        deny_handles: Option<PathBuf>,
        /// Keep review rows in the main output
        #[arg(long)]
        include_review: bool,
    },
    /// Write a snapshot of handles
    Snapshot {
        file: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        progress: Option<PathBuf>,
        #[arg(long)]
        no_resume: bool,
    },
    /// Diff two snapshots
    Diff { old: PathBuf, new: PathBuf },
    /// Check score files for duplicates, stale rows, and missing fields
    Check {
        files: Vec<PathBuf>,
        #[arg(long)]
        min_score: Option<f64>,
        /// Re-lookup this many stored handles and flag score drift
        #[arg(long)]
        recheck: Option<usize>,
        #[arg(long, default_value_t = 0.01)]
        drift_tolerance: f64,
        /// Treat a missing date in a plain-text export as a stale error
        #[arg(long)]
        strict: bool,
    },
    /// Merge score files into one deduped list sorted by score
    Merge {
        files: Vec<PathBuf>,
        #[arg(long, default_value = "csv")]
        format: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Refresh a score database in place without dying on rate limits
    RefreshDb {
        db: PathBuf,
        /// Milliseconds between refresh requests. Default 4500.
        #[arg(long, default_value_t = 4500)]
        pace_ms: u64,
        /// Maximum requests in any rolling hour
        #[arg(long, default_value_t = 800)]
        hourly_budget: u64,
        /// Stop retrying after this many seconds
        #[arg(long, default_value_t = 21600)]
        deadline_secs: u64,
        /// First cooldown after a rate limit, in seconds
        #[arg(long, default_value_t = 1800)]
        cooldown_secs: u64,
        #[arg(long, default_value_t = 3600)]
        cooldown_cap_secs: u64,
        /// High-score seeds whose histories are harvested
        #[arg(long, default_value_t = 12)]
        seeds: usize,
        /// Seconds before the first keyless recovery probe
        #[arg(long, default_value_t = 1800)]
        keyless_probe_secs: u64,
        /// Seconds before the first account recovery probe
        #[arg(long, default_value_t = 3600)]
        account_probe_secs: u64,
        /// Stop after this many passes when accounts stay unfresh without a rate limit
        #[arg(long, default_value_t = 3)]
        max_passes: u32,
        /// Seconds to wait before another pass when accounts stay unfresh without a rate limit
        #[arg(long, default_value_t = 60)]
        pass_cooldown_secs: u64,
    },
    /// Show which refresh path is in use and when the next probe is due
    Status {
        /// Database CSV whose status file should be read
        db: Option<PathBuf>,
    },
    /// Save, inspect, or clear the Sorsa session cookie
    Auth {
        #[command(subcommand)]
        action: AuthCmd,
    },
}

#[derive(Subcommand, Debug)]
enum AuthCmd {
    /// Prompt for the Cookie value, or read it from stdin, and save the token file
    Set,
    /// Show whether a token is set, masked, and whether /v1/users/me accepts it
    Status,
    /// Delete the saved token file
    Clear,
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            if err.to_string().contains("HARD_STOP:") {
                ExitCode::from(3)
            } else {
                ExitCode::from(1)
            }
        }
    }
}

async fn run() -> Result<ExitCode> {
    sorsa_lens::auth::load_dotenv(Path::new(".env"))?;
    let cli = Cli::parse();
    let format = if cli.jsonl {
        Format::Jsonl
    } else if cli.json {
        Format::Json
    } else {
        Format::Table
    };

    if let Commands::RefreshDb {
        db,
        pace_ms,
        hourly_budget,
        deadline_secs,
        cooldown_secs,
        cooldown_cap_secs,
        seeds,
        keyless_probe_secs,
        account_probe_secs,
        max_passes,
        pass_cooldown_secs,
    } = &cli.command
    {
        let credential = sorsa_lens::auth::load_credential(cli.auth_token.as_deref())?;
        let cookie = credential.as_deref().map(sorsa_lens::auth::cookie_header);
        let keyless = build_refresh_client(&cli, *pace_ms, *hourly_budget)?;
        let account = if cookie.is_some() {
            Some(
                build_refresh_client(&cli, *pace_ms, *hourly_budget)?
                    .with_auth_cookie(cookie.clone()),
            )
        } else {
            None
        };
        let status_path = with_suffix(db, ".status.json");
        let report = sorsa_lens::refresh::refresh_db_with_fallback(
            &keyless,
            account.as_ref(),
            db,
            &RefreshOptions {
                seed_count: *seeds,
                deadline: Duration::from_secs(*deadline_secs),
                cooldown: Duration::from_secs(*cooldown_secs),
                cooldown_cap: Duration::from_secs(*cooldown_cap_secs),
                keyless_probe_secs: *keyless_probe_secs,
                account_probe_secs: *account_probe_secs,
                status_path: status_path.clone(),
                max_passes: *max_passes,
                pass_cooldown: Duration::from_secs(*pass_cooldown_secs),
            },
        )
        .await
        .map_err(|err| {
            anyhow::anyhow!(sorsa_lens::auth::redact(
                &format!("{err:#}"),
                credential.as_deref()
            ))
        })?;
        println!(
            "fresh {} stale {} requests {} 429s {} quota {}",
            report.fresh, report.stale, report.requests, report.http_429, report.quota_state
        );
        write_refresh_status(&status_path, &keyless, account.as_ref(), &report)?;
        return Ok(if report.stale == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        });
    }

    if let Commands::Status { db } = &cli.command {
        return print_status(db.as_deref(), cli.json || cli.jsonl);
    }

    if let Commands::Auth { action } = &cli.command {
        return run_auth(cli.auth_token.as_deref(), action, cli.json || cli.jsonl).await;
    }

    let client = build_client(&cli)?;
    let result = dispatch(&cli, &client, format).await;
    client.flush_cache().ok();
    client.flush_scores().ok();
    if cli.stats {
        let stats = client.stats();
        eprintln!(
            "requests: {} (suggest {}, account {}, histories {}, 429 {}) skipped_fresh {} spacing_ms {}",
            stats.total,
            stats.suggest,
            stats.account,
            stats.histories,
            stats.http_429,
            client.skipped_fresh(),
            client.current_spacing_ms()
        );
    }
    result
}

async fn dispatch(cli: &Cli, client: &ApiClient, format: Format) -> Result<ExitCode> {
    match &cli.command {
        Commands::Lookup { handles } => {
            if handles.is_empty() {
                anyhow::bail!("lookup needs at least one handle");
            }
            let records = lookup_with_wait(cli, client, handles).await?;
            let records = records_in_input_order(handles, records);
            let code = emit_lookups(cli, records, format, None)?;
            write_run_status(&default_status_path(cli, None), client, "ok")?;
            Ok(code)
        }
        Commands::Batch {
            file,
            format: batch_format,
            out,
            progress,
            no_resume,
        } => {
            let chosen = if cli.json || cli.jsonl {
                format
            } else {
                Format::parse(batch_format)?
            };
            if chosen == Format::Xlsx && out.is_none() {
                anyhow::bail!("xlsx output needs --out");
            }
            let text =
                fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
            let handles = parse_handles_from_text(&text);
            if handles.is_empty() {
                anyhow::bail!("no handles found in {}", file.display());
            }
            let progress_path = progress
                .clone()
                .unwrap_or_else(|| default_progress_path(file, out.as_deref()));
            let done =
                resumable_with_wait(cli, client, &handles, &progress_path, *no_resume).await?;
            let code = emit_lookups(cli, done.clone(), chosen, out.as_deref())?;
            finish_progress(&progress_path, &done)?;
            let status_path = out
                .as_ref()
                .map(|path| with_suffix(path, ".status.json"))
                .unwrap_or_else(|| with_suffix(file, ".status.json"));
            write_run_status(&status_path, client, "ok")?;
            Ok(code)
        }
        Commands::Discover {
            seed,
            enrich,
            min_score,
            people_only,
            keywords,
            exclude,
            people_lookup,
            deny_handles,
            include_review,
        } => {
            discover_one(
                cli,
                client,
                seed,
                *enrich,
                format,
                PeopleOpts {
                    people_only: *people_only,
                    keywords: keywords.clone(),
                    exclude: exclude.clone(),
                    people_lookup: *people_lookup,
                    target: None,
                    min_score: *min_score,
                    deny_handles: deny_handles.clone(),
                    include_review: *include_review,
                },
            )
            .await
        }
        Commands::Harvest {
            seeds,
            seeds_file,
            from_previous,
            min_score,
            max_seeds,
            format: harvest_format,
            out,
            people_only,
            target,
            keywords,
            exclude,
            people_lookup,
            deny_handles,
            include_review,
        } => {
            let chosen = if cli.json || cli.jsonl {
                format
            } else {
                Format::parse(harvest_format)?
            };
            run_harvest(
                cli,
                client,
                HarvestRequest {
                    seeds,
                    seeds_file: seeds_file.as_deref(),
                    from_previous: from_previous.as_deref(),
                    max_seeds: *max_seeds,
                    format: chosen,
                    out: out.as_deref(),
                    people: PeopleOpts {
                        people_only: *people_only || target.is_some(),
                        keywords: keywords.clone(),
                        exclude: exclude.clone(),
                        people_lookup: *people_lookup,
                        target: *target,
                        min_score: *min_score,
                        deny_handles: deny_handles.clone(),
                        include_review: *include_review,
                    },
                },
            )
            .await
        }
        Commands::FilterPeople {
            input,
            out,
            min_score,
            keywords,
            exclude,
            format: filter_format,
            people_lookup,
            deny_handles,
            include_review,
        } => {
            let chosen = if cli.json || cli.jsonl {
                format
            } else {
                Format::parse(filter_format)?
            };
            run_filter_people(
                cli,
                client,
                FilterPeopleRequest {
                    input,
                    out: out.as_deref(),
                    min_score: *min_score,
                    keywords: keywords.as_deref(),
                    exclude,
                    format: chosen,
                    people_lookup: *people_lookup,
                    deny_handles: deny_handles.as_deref(),
                    include_review: *include_review,
                },
            )
            .await
        }
        Commands::Snapshot {
            file,
            out,
            progress,
            no_resume,
        } => {
            let text =
                fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
            let handles = parse_handles_from_text(&text);
            if handles.is_empty() {
                anyhow::bail!("no handles found in {}", file.display());
            }
            let progress_path = progress
                .clone()
                .unwrap_or_else(|| default_progress_path(file, Some(out.as_path())));
            match resumable_with_wait(cli, client, &handles, &progress_path, *no_resume).await {
                Ok(records) => {
                    let code = publish_snapshot(cli, out, records, &progress_path)?;
                    if code == ExitCode::SUCCESS {
                        write_run_status(&snapshot_status_path(out), client, "ok")?;
                    } else {
                        write_run_status(&snapshot_status_path(out), client, "kept_last_good")?;
                    }
                    Ok(code)
                }
                Err(err) => {
                    client.flush_cache().ok();
                    keep_last_good_snapshot(out, &format!("{err:#}"), None, client)?;
                    Err(err)
                }
            }
        }
        Commands::Diff { old, new } => {
            let old_snap = load_snapshot(old)?;
            let new_snap = load_snapshot(new)?;
            let report = diff_snapshots(&old_snap, &new_snap);
            write_diff(
                &report,
                if format == Format::Table {
                    Format::Json
                } else {
                    format
                },
                None,
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::Check {
            files,
            min_score,
            recheck,
            drift_tolerance,
            strict: _,
        } => {
            run_check(
                cli,
                client,
                files,
                *min_score,
                *recheck,
                *drift_tolerance,
                format,
            )
            .await
        }
        Commands::Merge {
            files,
            format: merge_format,
            out,
        } => {
            if files.is_empty() {
                anyhow::bail!("merge needs at least one file");
            }
            let chosen = if cli.json || cli.jsonl {
                format
            } else {
                Format::parse(merge_format)?
            };
            let mut rows = Vec::new();
            for file in files {
                rows.extend(load_score_file(file)?);
            }
            let (mut kept, stale, drops) =
                merge_rows(rows, Utc::now(), cli.max_age_days, cli.allow_stale);
            for (index, record) in kept.iter_mut().enumerate() {
                record.rank = Some((index + 1) as u32);
            }
            write_merged(&kept, chosen, out.as_deref())?;
            write_side_lookups(out.as_deref(), "stale", &stale, chosen)?;
            write_duplicates(out.as_deref(), &drops)?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::RefreshDb { .. } => {
            unreachable!("refresh-db is handled before the shared client")
        }
        Commands::Status { .. } => unreachable!("status is handled before the shared client"),
        Commands::Auth { .. } => unreachable!("auth is handled before the shared client"),
    }
}

struct PeopleOpts {
    people_only: bool,
    keywords: Option<PathBuf>,
    exclude: Vec<PathBuf>,
    people_lookup: bool,
    target: Option<usize>,
    min_score: Option<f64>,
    deny_handles: Option<PathBuf>,
    include_review: bool,
}

async fn discover_one(
    cli: &Cli,
    client: &ApiClient,
    seed: &str,
    enrich: bool,
    format: Format,
    people: PeopleOpts,
) -> Result<ExitCode> {
    let min_score = people.min_score;
    let out = None;
    let seed_record = client.lookup(seed).await.map_err(api_to_anyhow)?;
    if seed_record.status != "ok" && seed_record.status != "no_score" {
        write_lookups(&[seed_record], format, out)?;
        return Ok(ExitCode::from(1));
    }
    let id = seed_record
        .id
        .clone()
        .context("seed account has no Sorsa id")?;
    let histories = client.histories(&id).await.map_err(api_to_anyhow)?;
    let hits = sorsa_lens::discover_from_histories(&histories);
    if enrich {
        let handles: Vec<String> = hits.iter().map(|hit| hit.handle.clone()).collect();
        let records = lookup_with_wait(cli, client, &handles).await?;
        let records = apply_people_lookups(client, records, &people).await?;
        let (mut records, dropped, review) = filter_people_records(records, &people)?;
        write_dropped_if_needed(out, &dropped, people.people_only)?;
        if people.people_only {
            write_review_records(out, &review, &people)?;
        }
        if people.include_review {
            records.extend(review);
        }
        emit_lookups(cli, records, format, out)
    } else {
        let mut hits = hits;
        if let Some(min) = min_score {
            hits.retain(|hit| {
                hit.score_value
                    .as_ref()
                    .and_then(|value| value.as_f64())
                    .map(|score| score >= min)
                    .unwrap_or(false)
            });
        }
        let hits = apply_people_hit_lookups(client, hits, &people).await?;
        let (mut hits, dropped, review) = filter_people_hits(hits, &people)?;
        write_dropped_if_needed(out, &dropped, people.people_only)?;
        if people.people_only {
            write_review_if_needed(out, &review, &people)?;
        }
        if people.include_review {
            hits.extend(review);
        }
        emit_discover(cli, hits, None, format, out)
    }
}

struct HarvestRequest<'a> {
    seeds: &'a [String],
    seeds_file: Option<&'a Path>,
    from_previous: Option<&'a Path>,
    max_seeds: usize,
    format: Format,
    out: Option<&'a Path>,
    people: PeopleOpts,
}

async fn run_harvest(
    cli: &Cli,
    client: &ApiClient,
    request: HarvestRequest<'_>,
) -> Result<ExitCode> {
    let HarvestRequest {
        seeds,
        seeds_file,
        from_previous,
        max_seeds,
        format,
        out,
        people,
    } = request;
    let min_score = people.min_score;
    let mut pending = harvest_seeds(
        seeds,
        seeds_file,
        from_previous,
        if people.target.is_some() {
            usize::MAX
        } else {
            max_seeds
        },
    )?;
    let mut used = std::collections::HashSet::new();
    let mut hits = Vec::new();
    let mut rounds = 0usize;
    loop {
        let batch: Vec<String> = pending
            .drain(..)
            .filter(|seed| used.insert(seed.to_ascii_lowercase()))
            .take(max_seeds.max(1))
            .collect();
        if batch.is_empty() {
            break;
        }
        rounds += 1;
        for seed in &batch {
            let seed_record = match client.lookup(seed).await {
                Ok(record) => record,
                Err(err) if people.target.is_some() => {
                    eprintln!("harvest stopped: {err}");
                    pending.clear();
                    break;
                }
                Err(err) => return Err(api_to_anyhow(err)),
            };
            let Some(id) = seed_record.id.clone() else {
                continue;
            };
            let histories = match client.histories(&id).await {
                Ok(payload) => payload,
                Err(err) if people.target.is_some() => {
                    eprintln!("harvest stopped: {err}");
                    pending.clear();
                    break;
                }
                Err(err) => return Err(api_to_anyhow(err)),
            };
            hits.extend(sorsa_lens::discover_from_histories(&histories));
        }
        let prepared = prepare_people_hits(cli, client, hits.clone(), min_score, &people).await?;
        if let Some(target) = people.target {
            if prepared.0.len() >= target {
                break;
            }
            for hit in &prepared.0 {
                if !used.contains(&hit.handle.to_ascii_lowercase()) {
                    pending.push(hit.handle.clone());
                }
            }
            if pending.is_empty() || rounds > 50 {
                break;
            }
        } else {
            break;
        }
    }
    if !people.people_only {
        let code = emit_discover(cli, hits, min_score, format, out)?;
        let status_path = out
            .map(|path| with_suffix(path, ".status.json"))
            .unwrap_or_else(|| default_status_path(cli, seeds_file));
        write_run_status(&status_path, client, "ok")?;
        return Ok(code);
    }
    let (mut kept, dropped, review) =
        prepare_people_hits(cli, client, hits, min_score, &people).await?;
    write_dropped_if_needed(out, &dropped, true)?;
    write_review_if_needed(out, &review, &people)?;
    if people.include_review {
        kept.extend(review.iter().cloned());
    }
    let shortfall = people
        .target
        .map(|target| target.saturating_sub(kept.len()))
        .unwrap_or(0);
    if let Some(target) = people.target {
        kept.truncate(target);
    }
    eprintln!(
        "kept {} dropped {} review {} target {} shortfall {}",
        kept.len(),
        dropped.len(),
        review.len(),
        people.target.unwrap_or(kept.len()),
        shortfall
    );
    let code = emit_discover(cli, kept, None, format, out)?;
    if shortfall > 0 {
        let status_path = out
            .map(|path| with_suffix(path, ".status.json"))
            .unwrap_or_else(|| default_status_path(cli, seeds_file));
        write_run_status(&status_path, client, "ok")?;
        return Ok(ExitCode::from(1));
    }
    let status_path = out
        .map(|path| with_suffix(path, ".status.json"))
        .unwrap_or_else(|| default_status_path(cli, seeds_file));
    write_run_status(&status_path, client, "ok")?;
    Ok(code)
}

async fn prepare_people_hits(
    cli: &Cli,
    client: &ApiClient,
    mut hits: Vec<sorsa_lens::models::DiscoverHit>,
    min_score: Option<f64>,
    people: &PeopleOpts,
) -> Result<(
    Vec<sorsa_lens::models::DiscoverHit>,
    Vec<sorsa_lens::people::DroppedAccount>,
    Vec<sorsa_lens::models::DiscoverHit>,
)> {
    let now = Utc::now();
    for hit in &mut hits {
        annotate_discover(hit, now, cli.max_age_days);
    }
    if let Some(min) = min_score {
        hits.retain(|hit| {
            hit.score_value
                .as_ref()
                .and_then(|value| value.as_f64())
                .map(|score| score >= min)
                .unwrap_or(false)
        });
    }
    let (mut hits, _) = dedupe_discover(hits);
    let (fresh, _) = split_stale_discover(hits, cli.allow_stale);
    hits = fresh;
    hits = apply_people_hit_lookups(client, hits, people).await?;
    filter_people_hits(hits, people)
}

async fn apply_people_hit_lookups(
    client: &ApiClient,
    hits: Vec<sorsa_lens::models::DiscoverHit>,
    people: &PeopleOpts,
) -> Result<Vec<sorsa_lens::models::DiscoverHit>> {
    if !people.people_lookup {
        return Ok(hits);
    }
    let mut out = Vec::new();
    for mut hit in hits {
        if let Ok(record) = client.lookup(&hit.handle).await {
            if record.name.is_some() {
                hit.name = record.name;
            }
            if !record.tags.is_empty() {
                hit.tags = record.tags;
            }
            if record.description.is_some() {
                hit.bio = record.description;
            }
            if record.category.is_some() {
                hit.category = record.category;
            }
        }
        out.push(hit);
    }
    Ok(out)
}

async fn apply_people_lookups(
    client: &ApiClient,
    records: Vec<LookupRecord>,
    people: &PeopleOpts,
) -> Result<Vec<LookupRecord>> {
    if !people.people_lookup {
        return Ok(records);
    }
    let mut out = Vec::new();
    for record in records {
        match client.lookup(&record.handle).await {
            Ok(fresh) => out.push(fresh),
            Err(_) => out.push(record),
        }
    }
    Ok(out)
}

fn filter_people_hits(
    hits: Vec<sorsa_lens::models::DiscoverHit>,
    people: &PeopleOpts,
) -> Result<(
    Vec<sorsa_lens::models::DiscoverHit>,
    Vec<sorsa_lens::people::DroppedAccount>,
    Vec<sorsa_lens::models::DiscoverHit>,
)> {
    if !people.people_only {
        return Ok((hits, Vec::new(), Vec::new()));
    }
    let keywords = sorsa_lens::people::KeywordList::load(people.keywords.as_deref())?;
    let excluded = sorsa_lens::people::load_exclude(&people.exclude)?;
    let denied = sorsa_lens::people::load_deny_handles(people.deny_handles.as_deref())?;
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    let mut review = Vec::new();
    for hit in hits {
        let view = sorsa_lens::people::view_from_hit(&hit);
        if excluded.contains(&hit.handle.to_ascii_lowercase()) {
            dropped.push(sorsa_lens::people::dropped_from(&view, "excluded".into()));
            continue;
        }
        match sorsa_lens::people::classify(&view, &keywords, &denied) {
            sorsa_lens::people::Verdict::Keep => kept.push(hit),
            sorsa_lens::people::Verdict::Review(_) => review.push(hit),
            sorsa_lens::people::Verdict::Drop(reason) => {
                dropped.push(sorsa_lens::people::dropped_from(&view, reason));
            }
        }
    }
    kept.sort_by(|a, b| {
        b.score_value
            .as_ref()
            .and_then(|value| value.as_f64())
            .partial_cmp(&a.score_value.as_ref().and_then(|value| value.as_f64()))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok((kept, dropped, review))
}

fn filter_people_records(
    records: Vec<LookupRecord>,
    people: &PeopleOpts,
) -> Result<(
    Vec<LookupRecord>,
    Vec<sorsa_lens::people::DroppedAccount>,
    Vec<LookupRecord>,
)> {
    if !people.people_only {
        return Ok((records, Vec::new(), Vec::new()));
    }
    let keywords = sorsa_lens::people::KeywordList::load(people.keywords.as_deref())?;
    let excluded = sorsa_lens::people::load_exclude(&people.exclude)?;
    let denied = sorsa_lens::people::load_deny_handles(people.deny_handles.as_deref())?;
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    let mut review = Vec::new();
    for record in records {
        let view = sorsa_lens::people::view_from_record(&record);
        if excluded.contains(&record.handle.to_ascii_lowercase()) {
            dropped.push(sorsa_lens::people::dropped_from(&view, "excluded".into()));
            continue;
        }
        match sorsa_lens::people::classify(&view, &keywords, &denied) {
            sorsa_lens::people::Verdict::Keep => kept.push(record),
            sorsa_lens::people::Verdict::Review(_) => {
                review.push(record);
            }
            sorsa_lens::people::Verdict::Drop(reason) => {
                dropped.push(sorsa_lens::people::dropped_from(&view, reason));
            }
        }
    }
    Ok((kept, dropped, review))
}

fn review_reason(view: &sorsa_lens::people::PersonView, people: &PeopleOpts) -> String {
    let Ok(keywords) = sorsa_lens::people::KeywordList::load(people.keywords.as_deref()) else {
        return "review".into();
    };
    let denied =
        sorsa_lens::people::load_deny_handles(people.deny_handles.as_deref()).unwrap_or_default();
    match sorsa_lens::people::classify(view, &keywords, &denied) {
        sorsa_lens::people::Verdict::Review(reason) => format!("review:{reason}"),
        _ => "review".into(),
    }
}

fn write_review_records(
    out: Option<&Path>,
    review: &[LookupRecord],
    people: &PeopleOpts,
) -> Result<()> {
    let rows: Vec<sorsa_lens::people::DroppedAccount> = review
        .iter()
        .map(|record| {
            let view = sorsa_lens::people::view_from_record(record);
            let reason = review_reason(&view, people);
            sorsa_lens::people::dropped_from(&view, reason)
        })
        .collect();
    sorsa_lens::people::write_dropped(&sorsa_lens::people::review_path(out), &rows)
}

fn write_review_if_needed(
    out: Option<&Path>,
    review: &[sorsa_lens::models::DiscoverHit],
    people: &PeopleOpts,
) -> Result<()> {
    let rows: Vec<sorsa_lens::people::DroppedAccount> = review
        .iter()
        .map(|hit| {
            let view = sorsa_lens::people::view_from_hit(hit);
            let reason = review_reason(&view, people);
            sorsa_lens::people::dropped_from(&view, reason)
        })
        .collect();
    sorsa_lens::people::write_dropped(&sorsa_lens::people::review_path(out), &rows)
}

fn write_dropped_if_needed(
    out: Option<&Path>,
    dropped: &[sorsa_lens::people::DroppedAccount],
    people_only: bool,
) -> Result<()> {
    if !people_only {
        return Ok(());
    }
    sorsa_lens::people::write_dropped(&sorsa_lens::people::dropped_path(out), dropped)
}

struct FilterPeopleRequest<'a> {
    input: &'a Path,
    out: Option<&'a Path>,
    min_score: Option<f64>,
    keywords: Option<&'a Path>,
    exclude: &'a [PathBuf],
    format: Format,
    people_lookup: bool,
    deny_handles: Option<&'a Path>,
    include_review: bool,
}

async fn run_filter_people(
    cli: &Cli,
    client: &ApiClient,
    request: FilterPeopleRequest<'_>,
) -> Result<ExitCode> {
    let input = request.input;
    let out = request.out;
    let min_score = request.min_score;
    let keywords = request.keywords;
    let exclude = request.exclude;
    let format = request.format;
    let people_lookup = request.people_lookup;
    let deny_handles = request.deny_handles;
    let include_review = request.include_review;
    let rows = load_score_file(input)?;
    let mut records = Vec::new();
    let now = Utc::now();
    for row in rows {
        if row.malformed.is_some() {
            continue;
        }
        let mut record = row.record;
        annotate_lookup(&mut record, now, cli.max_age_days);
        if let Some(min) = min_score {
            if record.score_f64().map(|score| score < min).unwrap_or(true) {
                continue;
            }
        }
        if record.fresh != Some(true) && !cli.allow_stale {
            continue;
        }
        records.push(record);
    }
    let people = PeopleOpts {
        people_only: true,
        keywords: keywords.map(Path::to_path_buf),
        exclude: exclude.to_vec(),
        people_lookup,
        target: None,
        min_score,
        deny_handles: deny_handles.map(Path::to_path_buf),
        include_review,
    };
    let records = apply_people_lookups(client, records, &people).await?;
    let (mut kept, dropped, review) = filter_people_records(records, &people)?;
    write_dropped_if_needed(out, &dropped, true)?;
    write_review_records(out, &review, &people)?;
    let review_count = review.len();
    if include_review {
        kept.extend(review);
    }
    eprintln!(
        "kept {} dropped {} review {} target {} shortfall 0",
        kept.len(),
        dropped.len(),
        review_count,
        kept.len()
    );
    write_lookups(&kept, format, out)?;
    Ok(ExitCode::SUCCESS)
}

fn harvest_seeds(
    seeds: &[String],
    seeds_file: Option<&Path>,
    from_previous: Option<&Path>,
    max_seeds: usize,
) -> Result<Vec<String>> {
    let mut out = seeds.to_vec();
    if let Some(path) = seeds_file {
        let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        out.extend(parse_handles_from_text(&text));
    }
    if let Some(path) = from_previous {
        let mut rows = load_score_file(path)?;
        rows.sort_by(|a, b| {
            b.record
                .score_f64()
                .partial_cmp(&a.record.score_f64())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out.extend(rows.into_iter().map(|row| row.record.handle));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|handle| seen.insert(handle.to_ascii_lowercase()));
    out.truncate(max_seeds);
    if out.is_empty() {
        anyhow::bail!("harvest needs seeds, --seeds-file, or --from-previous");
    }
    Ok(out)
}

async fn run_check(
    cli: &Cli,
    client: &ApiClient,
    files: &[PathBuf],
    min_score: Option<f64>,
    recheck: Option<usize>,
    drift_tolerance: f64,
    format: Format,
) -> Result<ExitCode> {
    let strict = matches!(&cli.command, Commands::Check { strict: true, .. });
    if files.is_empty() {
        anyhow::bail!("check needs at least one file");
    }
    let mut rows = Vec::new();
    for file in files {
        rows.extend(load_score_file(file)?);
    }
    let (kept, mut report) = check_rows(rows, Utc::now(), cli.max_age_days, min_score, strict);
    if let Some(limit) = recheck {
        for record in kept
            .iter()
            .filter(|record| record.status == "ok")
            .take(limit)
        {
            let live = client.lookup(&record.handle).await.map_err(api_to_anyhow)?;
            if score_drift(record.score_f64(), live.score_f64(), drift_tolerance) {
                report.drift.push(format!(
                    "{} stored {:?} current {:?}",
                    record.handle, record.score_value, live.score_value
                ));
            }
        }
    }
    if format == Format::Json || format == Format::Jsonl {
        let summary = serde_json::json!({
            "duplicates": report.duplicates,
            "stale": report.stale,
            "below_min": report.below_min,
            "missing_fields": report.missing_fields,
            "malformed": report.malformed,
            "drift": report.drift,
            "info": report.info,
            "hard_failures": report.hard_failures(),
        });
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!("duplicates: {}", report.duplicates.len());
        println!("stale: {}", report.stale.len());
        println!("below min score: {}", report.below_min.len());
        println!("missing fields: {}", report.missing_fields.len());
        println!("malformed: {}", report.malformed.len());
        println!("drift: {}", report.drift.len());
        println!("info: {}", report.info.len());
        for line in report
            .duplicates
            .iter()
            .map(|drop| format!("duplicate {}", drop.handle))
            .chain(report.stale.iter().cloned())
            .chain(report.below_min.iter().cloned())
            .chain(report.missing_fields.iter().cloned())
            .chain(report.malformed.iter().cloned())
            .chain(report.drift.iter().cloned())
            .chain(report.info.iter().cloned())
        {
            println!("- {line}");
        }
    }
    Ok(if report.hard_failures() == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn emit_lookups(
    cli: &Cli,
    mut records: Vec<LookupRecord>,
    format: Format,
    out: Option<&Path>,
) -> Result<ExitCode> {
    let now = Utc::now();
    for record in &mut records {
        annotate_lookup(record, now, cli.max_age_days);
    }
    let (records, drops) = dedupe_lookups(records);
    let (fresh, stale) = split_stale_lookups(records, cli.allow_stale);
    write_lookups(&fresh, format, out)?;
    write_side_lookups(out, "stale", &stale, format)?;
    write_duplicates(out, &drops)?;
    Ok(status_code(&fresh))
}

fn emit_discover(
    cli: &Cli,
    mut hits: Vec<sorsa_lens::models::DiscoverHit>,
    min_score: Option<f64>,
    format: Format,
    out: Option<&Path>,
) -> Result<ExitCode> {
    let now = Utc::now();
    for hit in &mut hits {
        annotate_discover(hit, now, cli.max_age_days);
    }
    if let Some(min) = min_score {
        hits.retain(|hit| {
            hit.score_value
                .as_ref()
                .and_then(|value| value.as_f64())
                .map(|score| score >= min)
                .unwrap_or(false)
        });
    }
    let (hits, drops) = dedupe_discover(hits);
    let (fresh, stale) = split_stale_discover(hits, cli.allow_stale);
    write_discover(&fresh, format, out)?;
    if !stale.is_empty() {
        let path = side_path(out, "stale", format);
        write_discover(&stale, side_format(format), Some(&path))?;
    }
    write_duplicates(out, &drops)?;
    Ok(ExitCode::SUCCESS)
}

fn write_side_lookups(
    out: Option<&Path>,
    kind: &str,
    records: &[LookupRecord],
    format: Format,
) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let path = side_path(out, kind, format);
    write_lookups(records, side_format(format), Some(&path))
}

fn write_duplicates(out: Option<&Path>, drops: &[DuplicateDrop]) -> Result<()> {
    if drops.is_empty() {
        return Ok(());
    }
    let path = side_path(out, "duplicates", Format::Jsonl);
    let mut bytes = Vec::new();
    for drop in drops {
        serde_json::to_writer(&mut bytes, drop)?;
        bytes.push(b'\n');
    }
    sorsa_lens::fsutil::atomic_write(&path, &bytes)
}

fn side_path(out: Option<&Path>, kind: &str, format: Format) -> PathBuf {
    let base = out
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("sorsa-lens"));
    let ext = match side_format(format) {
        Format::Csv => "csv",
        Format::Json => "json",
        _ => "jsonl",
    };
    with_suffix(&base, &format!(".{kind}.{ext}"))
}

fn side_format(format: Format) -> Format {
    match format {
        Format::Csv | Format::Xlsx => Format::Csv,
        Format::Json => Format::Json,
        _ => Format::Jsonl,
    }
}

fn build_client(cli: &Cli) -> Result<ApiClient> {
    let mut client = ApiClient::new(cli.concurrency, cli.spacing_ms)?
        .with_budget(cli.budget)
        .with_soft_limit(cli.wait_on_limit);
    if cli.slow {
        client = client.with_lookup_path(LookupPath::Slow);
    }
    let cache_path = cli.cache.clone().unwrap_or_else(default_cache_path);
    if !cli.no_cache {
        let cache = IdCache::open(&cache_path)?;
        client = client.with_cache(Arc::new(cache));
    }
    if !cli.no_skip_fresh {
        let scores = ScoreStore::open(ScoreStore::sibling_of(&cache_path))?;
        client = client.with_scores(Arc::new(scores), true);
    }
    Ok(client)
}

fn build_refresh_client(cli: &Cli, pace_ms: u64, hourly_budget: u64) -> Result<ApiClient> {
    let mut client = ApiClient::new(1, pace_ms)?
        .with_budget(cli.budget)
        .with_soft_limit(true)
        .with_long_limit(true)
        .with_burst_guard(std::env::var("SORSA_NO_BURST").ok().as_deref() != Some("1"))
        .with_hourly_budget(Some(hourly_budget))
        .with_lookup_path(LookupPath::Search);
    let cache_path = cli.cache.clone().unwrap_or_else(default_cache_path);
    if !cli.no_cache {
        client = client.with_cache(Arc::new(IdCache::open(&cache_path)?));
    }
    if !cli.no_skip_fresh {
        let scores = ScoreStore::open(ScoreStore::sibling_of(&cache_path))?;
        client = client.with_scores(Arc::new(scores), true);
    }
    Ok(client)
}

async fn lookup_with_wait(
    cli: &Cli,
    client: &ApiClient,
    handles: &[String],
) -> Result<Vec<LookupRecord>> {
    let mut waited = 0u64;
    let mut cooldown = 30 * 60;
    loop {
        match lookup_many(client, handles).await {
            Ok(records) => return Ok(records),
            Err(err) if cli.wait_on_limit && err.to_string().contains("RATE_LIMIT:") => {
                if waited >= cli.max_wait_secs {
                    return Err(err);
                }
                let sleep_for = cooldown.min(cli.max_wait_secs - waited);
                eprintln!("rate limited; cooling down {sleep_for}s before resume");
                tokio::time::sleep(Duration::from_secs(sleep_for)).await;
                waited += sleep_for;
                cooldown = (cooldown * 2).min(60 * 60);
                client.reset_after_limit();
            }
            Err(err) => return Err(err),
        }
    }
}

async fn resumable_with_wait(
    cli: &Cli,
    client: &ApiClient,
    handles: &[String],
    progress_path: &Path,
    no_resume: bool,
) -> Result<Vec<LookupRecord>> {
    let mut waited = 0u64;
    let mut cooldown = 30 * 60;
    let mut first = true;
    loop {
        match run_resumable(client, handles, progress_path, no_resume && first).await {
            Ok(records) => return Ok(records),
            Err(err) if cli.wait_on_limit && err.to_string().contains("RATE_LIMIT:") => {
                first = false;
                if waited >= cli.max_wait_secs {
                    return Err(anyhow::anyhow!("HARD_STOP:limit"));
                }
                let sleep_for = cooldown.min(cli.max_wait_secs.saturating_sub(waited));
                eprintln!("rate limited; cooling down {sleep_for}s before resume");
                tokio::time::sleep(Duration::from_secs(sleep_for)).await;
                waited += sleep_for;
                cooldown = (cooldown * 2).min(60 * 60);
                client.reset_after_limit();
            }
            Err(err) => return Err(err),
        }
    }
}

async fn run_resumable(
    client: &ApiClient,
    handles: &[String],
    progress_path: &Path,
    no_resume: bool,
) -> Result<Vec<LookupRecord>> {
    let mut done = prepare_resume(progress_path, handles, no_resume, Utc::now())?;
    let pending = pending_handles(handles, &done);
    let fresh = lookup_many_with_progress(client, &pending, progress_path).await?;
    done.extend(fresh);
    Ok(records_in_input_order(handles, done))
}

fn publish_snapshot(
    cli: &Cli,
    out: &Path,
    mut records: Vec<LookupRecord>,
    progress_path: &Path,
) -> Result<ExitCode> {
    let now = Utc::now();
    for record in &mut records {
        annotate_lookup(record, now, cli.max_age_days);
    }
    let (records, drops) = dedupe_lookups(records);
    let data_date = records.iter().find_map(|record| record.data_date.clone());
    let ready = snapshot_ready_to_publish(&records, data_date.as_deref(), now);
    let (fresh, stale) = split_stale_lookups(records, cli.allow_stale);
    write_side_lookups(Some(out), "stale", &stale, Format::Json)?;
    write_duplicates(Some(out), &drops)?;
    match ready {
        Ok(()) => {
            let snapshot = Snapshot {
                fetched_at: now.to_rfc3339(),
                data_date,
                status: Some("ok".into()),
                note: None,
                accounts: fresh.clone(),
            };
            sorsa_lens::output::write_snapshot(&snapshot, out)?;
            finish_progress(progress_path, &fresh)?;
            Ok(status_code(&fresh))
        }
        Err(reason) => {
            keep_last_good_snapshot_reason(out, &reason, data_date)?;
            Ok(ExitCode::from(1))
        }
    }
}

fn keep_last_good_snapshot(
    out: &Path,
    reason: &str,
    attempted_data_date: Option<String>,
    client: &ApiClient,
) -> Result<()> {
    keep_last_good_snapshot_reason(out, reason, attempted_data_date)?;
    write_run_status(&snapshot_status_path(out), client, "kept_last_good")
}

fn keep_last_good_snapshot_reason(
    out: &Path,
    reason: &str,
    attempted_data_date: Option<String>,
) -> Result<()> {
    let kept = out.exists();
    let status = SnapshotStatus {
        status: if kept {
            "kept_last_good".into()
        } else {
            "no_last_good".into()
        },
        reason: reason.to_string(),
        attempted_at: Utc::now().to_rfc3339(),
        attempted_data_date,
        kept_path: kept.then(|| out.display().to_string()),
        incomplete_path: (!kept).then(|| snapshot_incomplete_path(out).display().to_string()),
        requests: None,
        skipped_fresh: None,
        http_429: None,
        quota_state: None,
        auth_requests_today: None,
        served: None,
    };
    write_snapshot_status(&snapshot_status_path(out), &status)?;
    if kept {
        eprintln!(
            "warning: keeping last good snapshot at {} ({reason})",
            out.display()
        );
    } else {
        eprintln!("warning: today's snapshot is unavailable ({reason})");
    }
    Ok(())
}

fn default_status_path(cli: &Cli, input: Option<&Path>) -> PathBuf {
    if let Some(path) = input {
        return with_suffix(path, ".status.json");
    }
    let cache = cli.cache.clone().unwrap_or_else(default_cache_path);
    cache
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("sorsa-lens.status.json")
}

fn write_run_status(path: &Path, client: &ApiClient, status: &str) -> Result<()> {
    let stats = client.stats();
    let payload = SnapshotStatus {
        status: status.into(),
        reason: "run finished".into(),
        attempted_at: Utc::now().to_rfc3339(),
        attempted_data_date: client.shared_data_date(),
        kept_path: None,
        incomplete_path: None,
        requests: Some(stats.total),
        skipped_fresh: Some(client.skipped_fresh()),
        http_429: Some(stats.http_429),
        quota_state: Some(if client.has_auth() {
            "authenticated".into()
        } else {
            "keyless".into()
        }),
        auth_requests_today: Some(accumulate_auth_requests(path, client)),
        served: None,
    };
    write_snapshot_status(path, &payload)
}

fn write_refresh_status(
    path: &Path,
    client: &ApiClient,
    keyless: Option<&ApiClient>,
    report: &sorsa_lens::refresh::RefreshReport,
) -> Result<()> {
    let stats = client.stats();
    let extra = keyless.map(|item| item.stats().total).unwrap_or(0);
    let payload = SnapshotStatus {
        status: if report.stale == 0 { "ok" } else { "stale" }.into(),
        reason: "run finished".into(),
        attempted_at: Utc::now().to_rfc3339(),
        attempted_data_date: client.shared_data_date(),
        kept_path: None,
        incomplete_path: None,
        requests: Some(stats.total + extra),
        skipped_fresh: Some(client.skipped_fresh()),
        http_429: Some(stats.http_429),
        quota_state: Some(report.quota_state.clone()),
        auth_requests_today: Some(report.recovery.account_requests_today),
        served: Some(report.served.clone()),
    };
    write_snapshot_status(path, &payload)?;
    sorsa_lens::refresh::write_recovery_status(path, &report.recovery)
}

async fn run_auth(flag: Option<&str>, action: &AuthCmd, json: bool) -> Result<ExitCode> {
    match action {
        AuthCmd::Set => {
            let value = read_cookie_input()?;
            let path = sorsa_lens::auth::save_token(&value)?;
            println!("saved token file {}", path.display());
            Ok(ExitCode::SUCCESS)
        }
        AuthCmd::Clear => {
            let removed = sorsa_lens::auth::clear_token()?;
            if removed {
                println!("cleared token file");
            } else {
                println!("no token file");
            }
            if std::env::var("SORSA_TOKEN")
                .ok()
                .is_some_and(|value| !value.trim().is_empty())
            {
                println!("SORSA_TOKEN is still set in the environment");
            }
            Ok(ExitCode::SUCCESS)
        }
        AuthCmd::Status => {
            let source = sorsa_lens::auth::credential_source(flag);
            let credential = sorsa_lens::auth::load_credential(flag)?;
            let masked = credential
                .as_deref()
                .map(sorsa_lens::auth::mask_token)
                .unwrap_or_else(|| "none".into());
            let me =
                if let Some(cookie) = credential.as_deref().map(sorsa_lens::auth::cookie_header) {
                    check_users_me(&cookie).await?
                } else {
                    "not checked".into()
                };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "set": credential.is_some(),
                        "source": source,
                        "masked": masked,
                        "users_me": me,
                    }))?
                );
            } else {
                println!(
                    "token: {}",
                    if credential.is_some() {
                        "set"
                    } else {
                        "not set"
                    }
                );
                println!("source: {source}");
                println!("masked: {masked}");
                println!("users/me: {me}");
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn read_cookie_input() -> Result<String> {
    use std::io::{IsTerminal, Read};
    let value = if std::io::stdin().is_terminal() {
        rpassword::prompt_password("Paste the Sorsa Cookie value (input hidden): ")?
    } else {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        buf
    };
    let cookie = sorsa_lens::auth::cookie_header(&value);
    if !sorsa_lens::auth::looks_like_cookie_header(&cookie) {
        anyhow::bail!("that does not look like a Cookie header");
    }
    Ok(cookie)
}

async fn check_users_me(cookie: &str) -> Result<String> {
    let base = std::env::var("SORSA_API_BASE")
        .unwrap_or_else(|_| "https://api.sorsa.io/v1/accounts".into());
    let url = sorsa_lens::auth::users_me_url(&base);
    let client = reqwest::Client::builder()
        .user_agent("sorsa-lens/1.0 (+https://github.com/Sorosjenaka/Sorsa)")
        .timeout(Duration::from_secs(30))
        .build()?;
    let response = client
        .get(url)
        .header("Accept", "application/json")
        .header("Cookie", cookie)
        .send()
        .await?;
    let status = response.status();
    if status.is_success() {
        Ok("accepted".into())
    } else if status.as_u16() == 401 || status.as_u16() == 403 {
        Ok("rejected".into())
    } else {
        Ok(format!("HTTP {}", status.as_u16()))
    }
}

fn print_status(db: Option<&Path>, json: bool) -> Result<ExitCode> {
    let path = db
        .map(|db| with_suffix(db, ".status.json"))
        .unwrap_or_else(|| PathBuf::from("sorsa-lens.status.json"));
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let value: serde_json::Value = serde_json::from_str(&text)?;
    let recovery: sorsa_lens::recover::PathRecovery = value
        .get("recovery")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let now = Utc::now();
    if json {
        let payload = serde_json::json!({
            "path_in_use": recovery.path_in_use,
            "keyless_blocked_since": recovery.keyless_blocked_since,
            "keyless_next_probe_at": recovery.keyless_next_probe_at,
            "keyless_countdown_secs": recovery.countdown_secs(recovery.keyless_next_probe_at.as_deref(), now),
            "account_limited_since": recovery.account_limited_since,
            "account_next_probe_at": recovery.account_next_probe_at,
            "account_countdown_secs": recovery.countdown_secs(recovery.account_next_probe_at.as_deref(), now),
            "keyless_requests_today": recovery.keyless_requests_today,
            "account_requests_today": recovery.account_requests_today,
            "requests_day": recovery.requests_day,
            "progress": value.get("progress"),
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(ExitCode::SUCCESS);
    }
    println!("path {}", recovery.path_in_use);
    println!(
        "keyless blocked since {}",
        recovery.keyless_blocked_since.as_deref().unwrap_or("none")
    );
    println!(
        "keyless next probe {} countdown {}",
        recovery.keyless_next_probe_at.as_deref().unwrap_or("none"),
        recovery
            .countdown_secs(recovery.keyless_next_probe_at.as_deref(), now)
            .map(|secs| secs.to_string())
            .unwrap_or_else(|| "none".into())
    );
    println!(
        "account limited since {}",
        recovery.account_limited_since.as_deref().unwrap_or("none")
    );
    println!(
        "account next probe {} countdown {}",
        recovery.account_next_probe_at.as_deref().unwrap_or("none"),
        recovery
            .countdown_secs(recovery.account_next_probe_at.as_deref(), now)
            .map(|secs| secs.to_string())
            .unwrap_or_else(|| "none".into())
    );
    println!(
        "requests today keyless {} account {}",
        recovery.keyless_requests_today, recovery.account_requests_today
    );
    Ok(ExitCode::SUCCESS)
}

fn accumulate_auth_requests(path: &Path, client: &ApiClient) -> u64 {
    let today = Utc::now().date_naive().to_string();
    let previous = fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<SnapshotStatus>(&text).ok())
        .filter(|status| status.attempted_at.starts_with(&today))
        .and_then(|status| status.auth_requests_today)
        .unwrap_or(0);
    if client.has_auth() {
        previous + client.stats().total
    } else {
        previous
    }
}

async fn lookup_many(client: &ApiClient, handles: &[String]) -> Result<Vec<LookupRecord>> {
    lookup_many_inner(client, handles, None).await
}

async fn lookup_many_with_progress(
    client: &ApiClient,
    handles: &[String],
    progress: &Path,
) -> Result<Vec<LookupRecord>> {
    lookup_many_inner(client, handles, Some(progress.to_path_buf())).await
}

async fn lookup_many_inner(
    client: &ApiClient,
    handles: &[String],
    progress: Option<PathBuf>,
) -> Result<Vec<LookupRecord>> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }
    let mut set = JoinSet::new();
    let progress = progress.map(|path| Arc::new(Mutex::new(path)));
    for handle in handles {
        let client = client.clone();
        let handle = handle.clone();
        let progress = progress.clone();
        set.spawn(async move {
            let record = match client.lookup(&handle).await {
                Ok(record) => record,
                Err(err)
                    if is_hard_stop(&err)
                        || is_budget_stop(&err)
                        || matches!(err, ApiError::RateLimited(_)) =>
                {
                    return Err(err);
                }
                Err(err) => {
                    let mut record = LookupRecord::empty(&handle, "error");
                    record.error = Some(err.to_string());
                    record
                }
            };
            if let Some(path) = progress {
                let path = path.lock().await;
                if let Err(err) = append_progress(&path, &record) {
                    return Err(ApiError::Other(err));
                }
            }
            Ok(record)
        });
    }

    let mut records = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(record)) => records.push(record),
            Ok(Err(err)) => {
                set.abort_all();
                client.flush_cache().ok();
                return Err(api_to_anyhow(err));
            }
            Err(err) => anyhow::bail!("task failed: {err}"),
        }
    }
    Ok(records)
}

fn status_code(records: &[LookupRecord]) -> ExitCode {
    if records.iter().any(|record| record.status == "error") {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn api_to_anyhow(err: ApiError) -> anyhow::Error {
    match err {
        ApiError::HardStop(code) => anyhow::anyhow!("HARD_STOP:{code}"),
        ApiError::RateLimited(code) => anyhow::anyhow!("RATE_LIMIT:{code}"),
        ApiError::Budget(budget) => anyhow::anyhow!("BUDGET_STOP:{budget}"),
        other => anyhow::anyhow!(other),
    }
}
