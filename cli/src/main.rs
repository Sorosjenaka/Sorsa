use anyhow::{Context, Result};
use chrono::Utc;
use clap::{Parser, Subcommand};
use sorsa_lens::api::{is_hard_stop, ApiClient, ApiError};
use sorsa_lens::models::{LookupRecord, Snapshot};
use sorsa_lens::output::{write_diff, write_discover, write_lookups, write_snapshot, Format};
use sorsa_lens::parse::parse_handles_from_text;
use sorsa_lens::snapshot::{diff_snapshots, load_snapshot};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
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
        /// Ignore an existing progress file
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
    let client = ApiClient::new(cli.concurrency, cli.spacing_ms)?;

    match cli.command {
        Commands::Lookup { handles } => {
            if handles.is_empty() {
                anyhow::bail!("lookup needs at least one handle");
            }
            let records = lookup_many(&client, &handles).await?;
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
            let text =
                fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
            let handles = parse_handles_from_text(&text);
            if handles.is_empty() {
                anyhow::bail!("no handles found in {}", file.display());
            }
            let progress_path =
                progress.unwrap_or_else(|| default_progress_path(&file, out.as_deref()));
            let mut done = if no_resume {
                Vec::new()
            } else {
                load_progress(&progress_path)?
            };
            let done_keys: HashSet<String> = done
                .iter()
                .map(|record| record.handle.to_ascii_lowercase())
                .collect();
            let pending: Vec<String> = handles
                .iter()
                .filter(|handle| !done_keys.contains(&handle.to_ascii_lowercase()))
                .cloned()
                .collect();
            let fresh = lookup_many_with_progress(&client, &pending, &progress_path).await?;
            done.extend(fresh);
            let order: Vec<String> = handles.iter().map(|h| h.to_ascii_lowercase()).collect();
            done.sort_by_key(|record| {
                order
                    .iter()
                    .position(|handle| handle == &record.handle.to_ascii_lowercase())
                    .unwrap_or(usize::MAX)
            });
            let chosen = if cli.json || cli.jsonl {
                format
            } else {
                Format::parse(&batch_format)?
            };
            write_lookups(&done, chosen, out.as_deref())?;
            Ok(status_code(&done))
        }
        Commands::Discover { seed, enrich } => {
            let seed_record = client.lookup(&seed).await.map_err(api_to_anyhow)?;
            if seed_record.status != "ok" && seed_record.status != "no_score" {
                write_lookups(&[seed_record], format, None)?;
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
                let records = lookup_many(&client, &handles).await?;
                write_lookups(&records, format, None)?;
                Ok(status_code(&records))
            } else {
                write_discover(&hits, format, None)?;
                Ok(ExitCode::SUCCESS)
            }
        }
        Commands::Snapshot { file, out } => {
            let text =
                fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
            let handles = parse_handles_from_text(&text);
            let records = lookup_many(&client, &handles).await?;
            let data_date = records.iter().find_map(|record| record.data_date.clone());
            let snapshot = Snapshot {
                fetched_at: Utc::now().to_rfc3339(),
                data_date,
                accounts: records.clone(),
            };
            write_snapshot(&snapshot, &out)?;
            Ok(status_code(&records))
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
    }
}

fn default_progress_path(input: &Path, out: Option<&Path>) -> PathBuf {
    if let Some(out) = out {
        PathBuf::from(format!("{}.progress.jsonl", out.display()))
    } else {
        PathBuf::from(format!("{}.progress.jsonl", input.display()))
    }
}

fn load_progress(path: &Path) -> Result<Vec<LookupRecord>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path)?;
    let mut records = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        records.push(serde_json::from_str(line)?);
    }
    Ok(records)
}

fn append_progress(path: &Path, record: &LookupRecord) -> Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    serde_json::to_writer(&mut file, record)?;
    file.write_all(b"\n")?;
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
                return Err(api_to_anyhow(err));
            }
            Err(err) => anyhow::bail!("task failed: {err}"),
        }
    }
    records.sort_by_key(|record| record.handle.to_ascii_lowercase());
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
