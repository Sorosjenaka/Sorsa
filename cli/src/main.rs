use anyhow::{Context, Result};
use chrono::Utc;
use clap::{Parser, Subcommand};
use sorsa_lens::api::{is_hard_stop, ApiClient, ApiError, LookupPath};
use sorsa_lens::batch::{
    append_progress, default_progress_path, finish_progress, pending_handles, prepare_resume,
    records_in_input_order,
};
use sorsa_lens::cache::{default_cache_path, IdCache};
use sorsa_lens::models::{LookupRecord, Snapshot, SnapshotStatus};
use sorsa_lens::output::{write_diff, write_discover, write_lookups, Format};
use sorsa_lens::parse::parse_handles_from_text;
use sorsa_lens::snapshot::{
    diff_snapshots, load_snapshot, snapshot_incomplete_path, snapshot_ready_to_publish,
    snapshot_status_path, write_snapshot_status,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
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
        /// Resume file (JSONL of completed records)
        #[arg(long)]
        progress: Option<PathBuf>,
        /// Start over and replace the progress file
        #[arg(long)]
        no_resume: bool,
    },
    /// Discover accounts from a seed handle's recent followers and feeds
    Discover {
        seed: String,
        /// Also look up each discovered handle
        #[arg(long)]
        enrich: bool,
    },
    /// Write a snapshot of handles
    Snapshot {
        file: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Resume file (JSONL of completed records)
        #[arg(long)]
        progress: Option<PathBuf>,
        /// Start over and replace the progress file
        #[arg(long)]
        no_resume: bool,
    },
    /// Diff two snapshots
    Diff { old: PathBuf, new: PathBuf },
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
    let cli = Cli::parse();
    let format = if cli.jsonl {
        Format::Jsonl
    } else if cli.json {
        Format::Json
    } else {
        Format::Table
    };
    let client = build_client(&cli)?;

    let result = match cli.command {
        Commands::Lookup { handles } => {
            if handles.is_empty() {
                anyhow::bail!("lookup needs at least one handle");
            }
            let records = lookup_many(&client, &handles).await?;
            let records = records_in_input_order(&handles, records);
            write_lookups(&records, format, None)?;
            Ok(status_code(&records))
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
                Format::parse(&batch_format)?
            };
            if chosen == Format::Xlsx && out.is_none() {
                anyhow::bail!("xlsx output needs --out");
            }
            let text =
                fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
            let handles = parse_handles_from_text(&text);
            if handles.is_empty() {
                anyhow::bail!("no handles found in {}", file.display());
            }
            let progress_path =
                progress.unwrap_or_else(|| default_progress_path(&file, out.as_deref()));
            let done = run_resumable(&client, &handles, &progress_path, no_resume).await?;
            write_lookups(&done, chosen, out.as_deref())?;
            finish_progress(&progress_path, &done)?;
            Ok(status_code(&done))
        }
        Commands::Discover { seed, enrich } => {
            let seed_record = client.lookup(&seed).await.map_err(api_to_anyhow)?;
            if seed_record.status != "ok" && seed_record.status != "no_score" {
                write_lookups(&[seed_record], format, None)?;
                Ok(ExitCode::from(1))
            } else {
                let id = seed_record
                    .id
                    .clone()
                    .context("seed account has no Sorsa id")?;
                let histories = client.histories(&id).await.map_err(api_to_anyhow)?;
                let hits = sorsa_lens::discover_from_histories(&histories);
                if enrich {
                    let handles: Vec<String> = hits.iter().map(|hit| hit.handle.clone()).collect();
                    let records = lookup_many(&client, &handles).await?;
                    write_lookups(&records, format, None)?;
                    Ok(status_code(&records))
                } else {
                    write_discover(&hits, format, None)?;
                    Ok(ExitCode::SUCCESS)
                }
            }
        }
        Commands::Snapshot {
            file,
            out,
            progress,
            no_resume,
        } => {
            let text =
                fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
            let handles = parse_handles_from_text(&text);
            if handles.is_empty() {
                anyhow::bail!("no handles found in {}", file.display());
            }
            let progress_path =
                progress.unwrap_or_else(|| default_progress_path(&file, Some(out.as_path())));
            match run_resumable(&client, &handles, &progress_path, no_resume).await {
                Ok(records) => publish_snapshot(&out, records, &progress_path),
                Err(err) => {
                    client.flush_cache().ok();
                    keep_last_good_snapshot(&out, &format!("{err:#}"), None)?;
                    Err(err)
                }
            }
        }
        Commands::Diff { old, new } => {
            let old_snap = load_snapshot(&old)?;
            let new_snap = load_snapshot(&new)?;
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
    };

    client.flush_cache().ok();
    if cli.stats {
        let stats = client.stats();
        eprintln!(
            "requests: {} (suggest {}, account {}, histories {}) spacing_ms {}",
            stats.total,
            stats.suggest,
            stats.account,
            stats.histories,
            client.current_spacing_ms()
        );
    }
    result
}

fn build_client(cli: &Cli) -> Result<ApiClient> {
    let mut client = ApiClient::new(cli.concurrency, cli.spacing_ms)?;
    if cli.slow {
        client = client.with_lookup_path(LookupPath::Slow);
    }
    if !cli.no_cache {
        let path = cli.cache.clone().unwrap_or_else(default_cache_path);
        let cache = IdCache::open(path)?;
        client = client.with_cache(Arc::new(cache));
    }
    Ok(client)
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
    out: &Path,
    records: Vec<LookupRecord>,
    progress_path: &Path,
) -> Result<ExitCode> {
    let data_date = records.iter().find_map(|record| record.data_date.clone());
    let now = Utc::now();
    match snapshot_ready_to_publish(&records, data_date.as_deref(), now) {
        Ok(()) => {
            let snapshot = Snapshot {
                fetched_at: now.to_rfc3339(),
                data_date,
                status: Some("ok".into()),
                note: None,
                accounts: records.clone(),
            };
            sorsa_lens::output::write_snapshot(&snapshot, out)?;
            finish_progress(progress_path, &records)?;
            let status_path = snapshot_status_path(out);
            if status_path.exists() {
                let _ = fs::remove_file(status_path);
            }
            Ok(status_code(&records))
        }
        Err(reason) => {
            keep_last_good_snapshot(out, &reason, data_date)?;
            let incomplete = Snapshot {
                fetched_at: now.to_rfc3339(),
                data_date: records.iter().find_map(|record| record.data_date.clone()),
                status: Some("incomplete".into()),
                note: Some(reason.clone()),
                accounts: records.clone(),
            };
            if !out.exists() {
                sorsa_lens::output::write_snapshot(&incomplete, &snapshot_incomplete_path(out))?;
            }
            finish_progress(progress_path, &records)?;
            Ok(ExitCode::from(1))
        }
    }
}

fn keep_last_good_snapshot(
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
                Err(err) if is_hard_stop(&err) => return Err(err),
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
        other => anyhow::anyhow!(other),
    }
}
