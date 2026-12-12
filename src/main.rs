use clap::{Parser, Subcommand};
use cta_gtfs_fixer::{Config, Feed, Manifest, RtContext, RtFixer, checks, fix_gtfs};
use gtfs_realtime::FeedMessage;
use prost::Message;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "Fix the CTA GTFS and GTFS-RT feeds")]
struct Cli {
    /// Directory with default.toml and fixes/<id>.toml (default: the embedded copy)
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Fix a static GTFS zip or directory.
    FixGtfs {
        #[arg(long = "in")]
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        manifest: Option<PathBuf>,
        /// Skip a fix whose assumptions are violated instead of failing.
        #[arg(long)]
        lenient: bool,
    },
    /// Remap RT .pb files to the fixed schedule.
    FixRt {
        #[arg(long)]
        manifest: PathBuf,
        /// Input .pb files; outputs go to --out-dir under the same file name.
        #[arg(long = "pb", required = true)]
        pbs: Vec<PathBuf>,
        #[arg(long)]
        out_dir: PathBuf,
        /// Train Tracker tmTrains.aspx JSON responses (destinations break branch ties).
        #[arg(long = "tt")]
        train_tracker: Vec<PathBuf>,
    },
    /// Check the invariants of a fixed feed.
    Check {
        #[arg(long)]
        fixed: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
    },
    /// Poll CTA RT and serve it remapped onto the fixed schedule over HTTP.
    Serve {
        /// Manifest of the fixed schedule. Default: the published release asset (see --manifest-url).
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long, default_value = cta_gtfs_fixer::serve::DEFAULT_MANIFEST_URL)]
        manifest_url: String,
        #[arg(long, default_value = "0.0.0.0:8080")]
        bind: String,
        /// CTA GTFS-RT API key (Catenary feed f-dp3-cta~official~rt).
        #[arg(long, env = "CTA_RT_KEY", hide_env_values = true)]
        key: Option<String>,
        /// Train Tracker API key (Catenary feed f-dp3-cta~rt). Falls back to the public map endpoint.
        #[arg(long, env = "CTA_TT_KEY", hide_env_values = true)]
        tt_key: Option<String>,
        /// Local development: Catenary-format key files used when --key / --tt-key are absent.
        #[arg(long, default_value = "secrets/gtfs-rt-key.ron")]
        key_file: PathBuf,
        #[arg(long, default_value = "secrets/traintracker-key.ron")]
        tt_key_file: PathBuf,
        #[arg(long, default_value_t = 15)]
        poll_secs: u64,
    },
}

fn load_cfg(dir: &Option<PathBuf>) -> cta_gtfs_fixer::Result<Config> {
    match dir {
        Some(d) => Config::from_dir(d),
        None => Ok(Config::embedded()),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let cli = Cli::parse();
    let mut cfg = load_cfg(&cli.config_dir)?;
    match cli.cmd {
        Cmd::FixGtfs {
            input,
            out,
            manifest,
            lenient,
        } => {
            if lenient {
                cfg.general.strict = false;
            }
            let mut fixed = fix_gtfs(Feed::open(&input)?, &cfg)?;
            if out.extension().is_some_and(|e| e == "zip") {
                fixed.feed.write_zip(&out)?;
            } else {
                fixed.feed.write_dir(&out)?;
            }
            if let Some(m) = manifest {
                std::fs::write(m, serde_json::to_vec(&fixed.manifest)?)?;
            }
            println!("{}", serde_json::to_string_pretty(&fixed.report)?);
        }
        Cmd::FixRt {
            manifest,
            pbs,
            out_dir,
            train_tracker,
        } => {
            let ctx = RtContext::from_manifest(&serde_json::from_slice::<Manifest>(
                &std::fs::read(manifest)?,
            )?);
            let mut fixer = RtFixer::new(ctx);
            fixer.log_assignments = true;
            for t in &train_tracker {
                fixer.set_train_tracker(&serde_json::from_slice(&std::fs::read(t)?)?);
            }
            std::fs::create_dir_all(&out_dir)?;
            // Trip updates first so vehicle positions reuse their assignments.
            let mut pbs = pbs;
            pbs.sort_by_key(|p| !p.to_string_lossy().contains("TripUpdates"));
            for p in pbs {
                let msg = FeedMessage::decode(std::fs::read(&p)?.as_slice())?;
                let out = fixer.process(msg);
                std::fs::write(out_dir.join(p.file_name().unwrap()), out.encode_to_vec())?;
            }
            eprintln!("{:?}", fixer.stats);
        }
        Cmd::Check { fixed, manifest } => {
            let m: Manifest = serde_json::from_slice(&std::fs::read(manifest)?)?;
            let mut feed = Feed::open(&fixed)?;
            let bad = checks::run(&mut feed, &m, &cfg)?;
            for b in bad.iter().take(50) {
                println!("FAIL {b}");
            }
            if !bad.is_empty() {
                println!("{} violations", bad.len());
                std::process::exit(1);
            }
            println!("all checks passed");
        }
        Cmd::Serve {
            manifest,
            manifest_url,
            bind,
            key,
            tt_key,
            key_file,
            tt_key_file,
            poll_secs,
        } => {
            let key = match key {
                Some(k) => k,
                None => cta_gtfs_fixer::serve::read_key(&key_file)
                    .map_err(|e| format!("no --key / CTA_RT_KEY and key file unusable: {e}"))?,
            };
            let tt_key = tt_key.or_else(|| cta_gtfs_fixer::serve::read_key(&tt_key_file).ok());
            let source = match manifest {
                Some(m) => cta_gtfs_fixer::serve::ManifestSource::File(m),
                None => cta_gtfs_fixer::serve::ManifestSource::Url(manifest_url),
            };
            cta_gtfs_fixer::serve::run(source, &bind, key, tt_key, poll_secs).await?;
        }
    }
    Ok(())
}
