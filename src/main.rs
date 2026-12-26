use clap::{Parser, Subcommand, ValueEnum};
use rustdm::browsers::{store, Browser};
use rustdm::daemon::launch::{daemon_exe_path, spawn_detached};
use rustdm::daemon::service::{daemon_holds_lock, DEFAULT_SETTLE_TIMEOUT};
use rustdm::daemon::speed::SpeedMeter;
use rustdm::dirs::default_downloads_dir;
use rustdm::engine::{
    build_client, download, resume_with_options, DownloadRequest, Outcome, PauseReason, Progress,
};
use rustdm::ipc::client::{connect_or_spawn, ClientError, DaemonClient, START_WAIT};
use rustdm::ipc::protocol::{
    AddDownloadParams, DaemonLimits, DownloadDefaults, DownloadSummary, QueuePosition,
    SetDefaultsParams, SetLimitsParams, ToolName,
};
use rustdm::ipc::transport::IpcEndpoint;
use rustdm::nmhost::install;
use rustdm::request_context::RequestContext;
use rustdm::shortcut;
use rustdm::tools::cli::{run as run_tools, ToolsCommand, UPDATE_WAIT};
use rustdm::tui::format::{
    format_bytes, format_eta, format_row, format_speed, format_speed_cap, status_label,
};
use rustdm::tui::single::{self, Claim};
use rustdm::tui::{run_interactive, run_plain, PLAIN_INTERVAL};
use rustdm::units::parse_speed;
use std::error::Error;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long `rdm` waits for a daemon it started to begin listening.
/// How often `rdm daemon stop` checks whether the daemon has exited.
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Time `rdm daemon stop` allows on top of the daemon's own settle timeout.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long a stopping daemon may take in all.
const STOP_TIMEOUT: Duration = DEFAULT_SETTLE_TIMEOUT.saturating_add(STOP_GRACE);

type CliResult = Result<(), Box<dyn Error + Send + Sync>>;

#[derive(Parser)]
#[command(
    name = "rdm",
    version = rustdm::VERSION,
    about = "Windows 11 resilient download manager"
)]
struct Cli {
    /// Daemon endpoint: a socket path on Unix, a pipe name on Windows
    #[arg(long, global = true)]
    endpoint: Option<String>,
    /// With no command, rdm opens the dashboard
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Download a file in the foreground
    Download {
        url: String,
        #[arg(long, default_value = "{downloads}/{name}")]
        out: String,
        #[arg(long, default_value_t = 8)]
        connections: u32,
    },
    /// Resume a paused download: a daemon id such as dl_3, or a .part.rdm state file
    Resume {
        target: String,
        /// Replacement URL, when resuming from a state file
        #[arg(long)]
        url: Option<String>,
    },
    /// Add a download to the background daemon, starting the daemon if needed
    Add {
        url: String,
        /// Folder to save into (default: the folder `rdm defaults` shows)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// File name to save as (default: taken from the server)
        #[arg(long)]
        name: Option<String>,
        /// Connections for this download (default: the number `rdm defaults` shows)
        #[arg(long)]
        connections: Option<usize>,
        /// Speed cap for this download alone, such as 500K or 2M
        #[arg(long, value_parser = parse_speed)]
        max_speed: Option<u64>,
        /// Page the link came from, sent as the Referer
        #[arg(long)]
        referer: Option<String>,
        /// User-Agent to send instead of rustdm's own
        #[arg(long)]
        user_agent: Option<String>,
        /// For a video page: best, audio, or a height such as 1080p (default: ask)
        #[arg(long)]
        quality: Option<String>,
    },
    /// Show what an AI app is told about the files on a page: checks the
    /// links (names, sizes, parts), downloads nothing
    Find {
        /// Page links
        pages: Vec<String>,
        /// A file of page links to check, one per line (# starts a note):
        /// one line per page
        #[arg(long)]
        list: Option<PathBuf>,
        /// Print the whole result as JSON
        #[arg(long)]
        json: bool,
    },
    /// List the background daemon's downloads in queue order
    List,
    /// Pause a background download (a queued one stays out of the queue)
    Pause { id: String },
    /// Start a download that waits for your OK (one Claude added outside the
    /// download folder, or from your home network)
    Allow { id: String },
    /// Stop a background download for good
    Cancel {
        id: String,
        /// Also delete the partial .part and .part.rdm files
        #[arg(long)]
        delete: bool,
    },
    /// Remove a finished, paused, or cancelled download from the list (files are kept)
    Remove { id: String },
    /// Move a download in the queue; queued downloads start in list order
    Move {
        id: String,
        #[arg(value_enum)]
        position: MoveTo,
    },
    /// Cap one download's speed, such as 500K or 2M; 0 or "off" removes the cap
    Speed {
        id: String,
        #[arg(value_parser = parse_speed)]
        max_speed: u64,
    },
    /// Start or pause a download by itself at a time such as 23:30, "in 2 hours"
    /// or "2026-12-18 02:00"; with neither time, clear its times
    Schedule {
        id: String,
        /// When it starts
        #[arg(long, value_parser = read_time)]
        start: Option<u64>,
        /// When it pauses
        #[arg(long, value_parser = read_time)]
        pause: Option<u64>,
    },
    /// Show or change how many downloads run at once and the total speed cap
    Limits {
        /// Downloads that run at the same time; the rest wait in the queue
        #[arg(long)]
        max_active: Option<usize>,
        /// Combined speed cap such as 500K, 2M or 1.5MiB (K = 1024 bytes); 0 or "off" removes it
        #[arg(long, value_parser = parse_speed)]
        max_speed: Option<u64>,
    },
    /// Show or change the folder, connections and speed cap new downloads start with
    Defaults {
        /// Folder new downloads save into
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Connections each new download opens, 1 to 16
        #[arg(long)]
        connections: Option<u32>,
        /// Speed cap for each new download such as 500K or 2M; 0 or "off" removes it
        #[arg(long, value_parser = parse_speed)]
        speed: Option<u64>,
        /// Open the dashboard when an AI app adds a download: on or off
        #[arg(
            long = "show-ai-downloads",
            alias = "show-claude-downloads",
            value_parser = parse_on_off
        )]
        show_claude_downloads: Option<bool>,
        /// Ask where to save each browser download: on or off
        #[arg(long, value_parser = parse_on_off)]
        ask_where_to_save: Option<bool>,
        /// Put new downloads in a folder for their type (Video, Music, ...): on or off
        #[arg(long, value_parser = parse_on_off)]
        sort_by_type: Option<bool>,
    },
    /// Show, update, or roll back the helper tools (yt-dlp, ffmpeg, deno) the daemon fetches
    Tools {
        #[command(subcommand)]
        action: Option<ToolsAction>,
    },
    /// Open the interactive dashboard (what plain `rdm` does)
    Tui {
        /// Print changing rows as plain text instead (automatic when output is not a terminal)
        #[arg(long)]
        plain: bool,
    },
    /// Start, stop, or check the background daemon
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    /// rustdm's icon in the notification area; the daemon starts it (Windows only)
    #[command(hide = true)]
    Tray,
    /// Connect Chrome and Edge so they hand downloads to rustdm
    Browser {
        #[command(subcommand)]
        action: BrowserAction,
    },
    /// Let AI apps download through rustdm: with no action, serve one over
    /// stdin and stdout (the app starts this itself)
    Mcp {
        #[command(subcommand)]
        action: Option<McpAction>,
    },
    /// Point the browsers and AI apps that already use rustdm at this copy
    /// (the Windows setup runs this)
    #[command(hide = true)]
    Reconnect,
    /// Add or remove the rustdm shortcut on the Desktop and in the Start menu
    Shortcut {
        #[command(subcommand)]
        action: shortcut::Action,
    },
    /// Install the newest rustdm from GitHub (Windows)
    Update {
        /// Only say whether a newer rustdm is out
        #[arg(long, conflicts_with = "undo")]
        check: bool,
        /// Go back to the version before the last update
        #[arg(long)]
        undo: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum MoveTo {
    Top,
    Up,
    Down,
    Bottom,
}

impl From<MoveTo> for QueuePosition {
    fn from(to: MoveTo) -> Self {
        match to {
            MoveTo::Top => QueuePosition::Top,
            MoveTo::Up => QueuePosition::Up,
            MoveTo::Down => QueuePosition::Down,
            MoveTo::Bottom => QueuePosition::Bottom,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ToolArg {
    YtDlp,
    Ffmpeg,
    Deno,
}

impl From<ToolArg> for ToolName {
    fn from(tool: ToolArg) -> Self {
        match tool {
            ToolArg::YtDlp => ToolName::YtDlp,
            ToolArg::Ffmpeg => ToolName::Ffmpeg,
            ToolArg::Deno => ToolName::Deno,
        }
    }
}

#[derive(Subcommand)]
enum ToolsAction {
    /// Check for newer versions (all installed tools, or just one, installing it if missing)
    Update {
        #[arg(value_enum)]
        tool: Option<ToolArg>,
    },
    /// Go back to a tool's previous version
    Rollback {
        #[arg(value_enum)]
        tool: ToolArg,
    },
}

#[derive(Subcommand)]
enum McpAction {
    /// Set up Claude Desktop, Claude Code, Codex, Cursor and Antigravity to use rustdm
    Install,
    /// Show which AI apps are set up to use rustdm
    Status,
    /// Remove rustdm from every AI app
    Uninstall,
    /// Make the files that connect any AI app by hand, and say where they are
    Files {
        /// The folder to make them in
        #[arg(long)]
        to: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum DaemonAction {
    /// Start the daemon if it is not already running
    Start,
    /// Show whether the daemon is running
    Status,
    /// Pause all downloads and stop the daemon
    Stop,
    /// Run the daemon in this window (rdm starts it in the background by itself)
    Run {
        /// Folder for the saved download queue (default: $RUSTDM_DATA_DIR, then
        /// %LOCALAPPDATA%\rustdm on Windows or ~/.local/state/rustdm elsewhere)
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum BrowserAction {
    /// Register the rustdm browser host (run again after moving the program folder)
    Install,
    /// Remove the registration
    Uninstall,
    /// Show what is registered
    Status,
}

fn main() -> ExitCode {
    // Tests on Windows use a copy of this program as a pretend tool.
    #[cfg(feature = "testing")]
    if rustdm::testing::fake_releases::answer_version_if_fake() {
        return ExitCode::SUCCESS;
    }
    // Chrome and Edge start rdm as the extension's host, with no command.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if rustdm::nmhost::entry::is_browser_call(&args) {
        return match rustdm::nmhost::entry::run(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(failure) => {
                eprintln!("rdm (browser host): {}", failure.message);
                ExitCode::from(failure.code)
            }
        };
    }
    let cli = Cli::parse();
    // The tray runs its own window loop, outside the async runtime.
    if matches!(cli.command, Some(Commands::Tray)) {
        return finish(rustdm::tray::run(endpoint_of(&cli)).map_err(Into::into));
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => return finish(Err(format!("cannot start: {e}").into())),
    };
    // The daemon logs to its own file as well; everything else to stderr.
    if !runs_daemon(&cli) {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            // stdout belongs to the command's output, and to MCP for `rdm mcp`.
            .with_writer(std::io::stderr)
            .init();
    }
    finish(runtime.block_on(run(cli)))
}

/// The exit code for a command's result, after printing any error.
fn finish(result: CliResult) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            // Double-clicked: the window closes with rdm, so keep it readable.
            if rustdm::console::started_on_its_own_window() {
                rustdm::console::pause_before_closing();
            }
            let stopped = e.downcast_ref::<rustdm::daemon::run::Stopped>();
            stopped.map_or(ExitCode::FAILURE, |s| ExitCode::from(s.exit_code()))
        }
    }
}

/// True for `rdm daemon run`.
fn runs_daemon(cli: &Cli) -> bool {
    matches!(
        cli.command,
        Some(Commands::Daemon {
            action: DaemonAction::Run { .. }
        })
    )
}

/// The daemon endpoint `--endpoint` names, or the usual one.
fn endpoint_of(cli: &Cli) -> IpcEndpoint {
    cli.endpoint
        .as_deref()
        .map(IpcEndpoint::from_arg)
        .unwrap_or_else(IpcEndpoint::default_endpoint)
}

async fn run(cli: Cli) -> CliResult {
    let endpoint = endpoint_of(&cli);

    match cli.command.unwrap_or(Commands::Tui { plain: false }) {
        Commands::Download {
            url,
            out,
            connections,
        } => download_foreground(&url, out, connections).await,
        Commands::Resume { target, url } => {
            if is_daemon_id(&target) && !Path::new(&target).exists() {
                if url.is_some() {
                    return Err("--url only applies when resuming from a state file".into());
                }
                let summary = DaemonClient::connect(&endpoint)
                    .await?
                    .resume(&target)
                    .await?;
                print_status(&summary);
                Ok(())
            } else {
                resume_foreground(Path::new(&target), url).await
            }
        }
        Commands::Add {
            url,
            dir,
            name,
            connections,
            max_speed,
            referer,
            user_agent,
            quality,
        } => {
            // No --cookie: a value on the command line lands in shell history
            // and in the process list. Cookies come from the browser link.
            let context = (referer.is_some() || user_agent.is_some()).then(|| RequestContext {
                referer,
                user_agent,
                ..Default::default()
            });
            let params = AddDownloadParams {
                url,
                destination: dir,
                filename: name,
                connections,
                max_bytes_per_sec: max_speed,
                context,
                quality,
                added_by: None,
                choice_id: None,
                page: None,
                ..Default::default()
            };
            add(&endpoint, params).await
        }
        Commands::List => list(&endpoint).await,
        Commands::Allow { id } => {
            let summary = DaemonClient::connect(&endpoint).await?.allow(&id).await?;
            print_status(&summary);
            Ok(())
        }
        Commands::Pause { id } => {
            let summary = DaemonClient::connect(&endpoint).await?.pause(&id).await?;
            print_status(&summary);
            Ok(())
        }
        Commands::Cancel { id, delete } => {
            let summary = DaemonClient::connect(&endpoint)
                .await?
                .cancel(&id, delete)
                .await?;
            print_status(&summary);
            Ok(())
        }
        Commands::Remove { id } => {
            let summary = DaemonClient::connect(&endpoint).await?.remove(&id).await?;
            println!("Removed {} ({})", summary.id, summary.filename);
            Ok(())
        }
        Commands::Move { id, position } => {
            DaemonClient::connect(&endpoint)
                .await?
                .move_download(&id, position.into())
                .await?;
            list(&endpoint).await
        }
        Commands::Speed { id, max_speed } => {
            let summary = DaemonClient::connect(&endpoint)
                .await?
                .set_download_speed(&id, max_speed)
                .await?;
            println!("{}: speed cap {}", summary.id, format_speed_cap(max_speed));
            Ok(())
        }
        Commands::Schedule { id, start, pause } => {
            DaemonClient::connect(&endpoint)
                .await?
                .schedule(&id, start, pause)
                .await?;
            list(&endpoint).await
        }
        Commands::Limits {
            max_active,
            max_speed,
        } => limits(&endpoint, max_active, max_speed).await,
        Commands::Defaults {
            dir,
            connections,
            speed,
            show_claude_downloads,
            ask_where_to_save,
            sort_by_type,
        } => {
            let ask = SetDefaultsParams {
                folder: dir.map(std::path::absolute).transpose()?,
                connections,
                max_bytes_per_sec: speed,
                show_claude_downloads,
                ask_before_ai_downloads: None,
                ai_slows_any_download: None,
                keep_awake: None,
                unpack_finished: None,
                ask_where_to_save,
                sort_by_type,
            };
            defaults(&endpoint, ask).await
        }
        Commands::Tools { action } => {
            let command = match action {
                None => ToolsCommand::Status,
                Some(ToolsAction::Update { tool }) => ToolsCommand::Update(tool.map(Into::into)),
                Some(ToolsAction::Rollback { tool }) => ToolsCommand::Rollback(tool.into()),
            };
            let mut client = start_daemon(&endpoint).await?;
            run_tools(&mut client, command, &mut std::io::stdout(), UPDATE_WAIT).await
        }
        Commands::Find { pages, list, json } => {
            use rustdm::mcp::find_cli::{pages_in, run as run_find, Show};
            let (pages, show) = match list {
                Some(file) => (pages_in(&std::fs::read_to_string(file)?), Show::Summary),
                None if json => (pages, Show::Json),
                None => (pages, Show::Answer),
            };
            if pages.is_empty() {
                return Err("give a page link, or --list with a file of them".into());
            }
            let mut client = start_daemon(&endpoint).await?;
            run_find(&mut client, &pages, show, &mut std::io::stdout()).await
        }
        Commands::Tui { plain } => tui(&endpoint, plain).await,
        Commands::Daemon { action } => match action {
            DaemonAction::Start => daemon_start(&endpoint).await,
            DaemonAction::Status => daemon_status(&endpoint).await,
            DaemonAction::Stop => daemon_stop(&endpoint).await,
            DaemonAction::Run { data_dir } => {
                let data_dir = rustdm::daemon::run::data_dir_or_default(data_dir);
                Ok(rustdm::daemon::run::run(endpoint, data_dir).await?)
            }
        },
        Commands::Browser { action } => browser(action),
        Commands::Tray => rustdm::tray::run(endpoint).map_err(Into::into),
        Commands::Mcp { action: None } => rustdm::mcp::serve_stdio(endpoint)
            .await
            .map_err(|e| e.to_string().into()),
        Commands::Mcp {
            action: Some(action),
        } => mcp_setup(action),
        Commands::Reconnect => {
            use rustdm::mcp::install::{this_rdm, Places, RealClaudeCli};
            for line in
                rustdm::reconnect::reconnect(&Places::from_env(), &RealClaudeCli, &this_rdm()?)
            {
                println!("{line}");
            }
            Ok(())
        }
        Commands::Shortcut { action } => {
            let this_exe = std::env::current_exe()?;
            Ok(shortcut::run(action, &this_exe, &mut std::io::stdout())?)
        }
        Commands::Update { check, undo } => {
            use rustdm::update::cli::{run as run_update, UpdateCommand};
            let command = match (check, undo) {
                (true, _) => UpdateCommand::Check,
                (_, true) => UpdateCommand::Undo,
                _ => UpdateCommand::Update,
            };
            let data_dir = rustdm::daemon::queue_store::default_data_dir();
            let sources = rustdm::update::Sources::github();
            run_update(command, &data_dir, &sources, &mut std::io::stdout()).await?;
            if rustdm::console::started_on_its_own_window() {
                rustdm::console::pause_before_closing();
            }
            Ok(())
        }
    }
}

async fn tui(endpoint: &IpcEndpoint, plain: bool) -> CliResult {
    if plain || !std::io::stdout().is_terminal() {
        let mut client = match DaemonClient::connect(endpoint).await {
            Err(ClientError::NotRunning) => {
                println!("rustdm is not running, so there are no background downloads.");
                return Ok(());
            }
            other => other?,
        };
        return run_plain(&mut client, &mut std::io::stdout(), PLAIN_INTERVAL).await;
    }
    // One dashboard at a time: the lock is held until this one closes.
    let _one_dashboard = match single::claim(endpoint) {
        Claim::First(guard) => guard,
        Claim::AlreadyOpen => {
            already_open();
            return Ok(());
        }
    };
    // Start the daemon before taking over the screen, so startup errors print normally.
    start_daemon(endpoint).await?;
    run_interactive(endpoint).await
}

/// Another dashboard is open: bring it forward, or say where it is when its
/// window can't be found (one inside a terminal such as Windows Terminal).
fn already_open() {
    if rustdm::tui::window::raise_open_dashboard() {
        return;
    }
    println!("{ALREADY_OPEN}");
    if rustdm::console::started_on_its_own_window() {
        rustdm::console::pause_before_closing();
    }
}

/// What a second dashboard says when the first one's window can't be found.
const ALREADY_OPEN: &str = "The rustdm dashboard is already open in another window.";

fn read_link(text: &str) -> Result<url::Url, String> {
    url::Url::parse(text)
        .map_err(|_| format!("this is not a link: {text} (a link starts with https://)"))
}

async fn download_foreground(url: &str, out: String, connections: u32) -> CliResult {
    let parsed_url = read_link(url)?;
    let progress = Arc::new(Progress::new());
    let req = DownloadRequest {
        url: parsed_url,
        template: out,
        downloads_dir: default_downloads_dir(),
        connections,
        progress: Arc::clone(&progress),
        cancel: Some(pause_on_ctrl_c()),
        file_name: None,
        max_request_bytes: None,
    };

    let printer = spawn_progress_printer(progress);
    let result = download(&build_client(), req).await;
    printer.abort();
    eprintln!();
    report_outcome("Download", result?);
    Ok(())
}

async fn resume_foreground(state: &Path, url: Option<String>) -> CliResult {
    let url_override = url.map(|u| read_link(&u)).transpose()?;
    let progress = Arc::new(Progress::new());
    let printer = spawn_progress_printer(Arc::clone(&progress));
    let result = resume_with_options(
        &build_client(),
        state,
        url_override,
        Some(progress),
        Some(pause_on_ctrl_c()),
    )
    .await;
    printer.abort();
    eprintln!();
    report_outcome("Resume", result?);
    Ok(())
}

/// A cancel flag that Ctrl+C sets, so a foreground download pauses and saves
/// its state instead of being killed.
fn pause_on_ctrl_c() -> tokio::sync::watch::Receiver<bool> {
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = cancel_tx.send(true);
    });
    cancel_rx
}

fn spawn_progress_printer(progress: Arc<Progress>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut meter = SpeedMeter::default();
        let mut interval = tokio::time::interval(Duration::from_millis(500));
        // Pad with spaces rather than an erase escape, which older Windows
        // consoles print as text.
        let mut last_len = 0;
        loop {
            interval.tick().await;
            let downloaded = progress.downloaded.load(Ordering::SeqCst);
            let speed = meter.record(Instant::now(), downloaded);
            let total = Some(progress.total.load(Ordering::SeqCst)).filter(|&t| t > 0);
            let line = progress_line(downloaded, total, speed);
            eprint!("\r{line:<width$}", width = last_len);
            last_len = line.len();
            let _ = std::io::stderr().flush();
        }
    })
}

/// "[rdm] 25.0 MiB / 100.0 MiB (25%)  2.0 MiB/s  ETA 37s", shortened when the
/// size is unknown.
fn progress_line(downloaded: u64, total: Option<u64>, speed: u64) -> String {
    let speed_text = format_speed(speed);
    match total {
        Some(total) => {
            let eta = (speed > 0).then(|| total.saturating_sub(downloaded) / speed);
            format!(
                "[rdm] {} / {} ({:.0}%)  {}  ETA {}",
                format_bytes(downloaded),
                format_bytes(total),
                downloaded as f64 * 100.0 / total as f64,
                speed_text,
                format_eta(eta)
            )
        }
        None => format!("[rdm] {}  {}", format_bytes(downloaded), speed_text),
    }
}

fn report_outcome(verb: &str, outcome: Outcome) {
    match outcome {
        Outcome::Completed { path, steals } => {
            eprintln!("{verb} complete: {} (steals: {steals})", path.display());
        }
        Outcome::Paused {
            reason: PauseReason::LinkExpired { status },
            state,
        } => {
            eprintln!(
                "Download paused ({}): state saved to {}",
                rustdm::error::link_status_message(status),
                state.display()
            );
        }
        Outcome::Paused { reason, state } => {
            eprintln!(
                "Download paused ({reason:?}): state saved to {}",
                state.display()
            );
        }
    }
}

/// Connect to the daemon, starting it if needed. One of an older version (its
/// Linux package was updated while it ran) is started again as this version;
/// its downloads pause and go on.
async fn start_daemon(endpoint: &IpcEndpoint) -> Result<DaemonClient, ClientError> {
    let mut client = connect_or_spawn_daemon(endpoint).await?;
    let runs = client.ping().await?.version;
    if !rustdm::update::is_newer(rustdm::VERSION, &runs) {
        return Ok(client);
    }
    client.shutdown().await?;
    wait_until_stopped(endpoint).await;
    connect_or_spawn_daemon(endpoint).await
}

async fn connect_or_spawn_daemon(endpoint: &IpcEndpoint) -> Result<DaemonClient, ClientError> {
    connect_or_spawn(
        endpoint,
        || spawn_detached(&daemon_exe_path()?, endpoint),
        START_WAIT,
    )
    .await
}

async fn add(endpoint: &IpcEndpoint, params: AddDownloadParams) -> CliResult {
    read_link(&params.url)?;
    // The daemon runs in another directory, so send it an absolute path. With
    // no --dir the daemon uses its default folder.
    let destination = params
        .destination
        .clone()
        .map(std::path::absolute)
        .transpose()?;

    let summary = start_daemon(endpoint)
        .await?
        .add(AddDownloadParams {
            destination,
            ..params
        })
        .await?;
    println!(
        "Added {} ({}, saving to {})",
        summary.id,
        status_label(summary.status),
        summary.destination.display()
    );
    Ok(())
}

/// "on" or "off".
fn parse_on_off(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("use on or off".to_string()),
    }
}

async fn defaults(endpoint: &IpcEndpoint, ask: SetDefaultsParams) -> CliResult {
    let mut client = DaemonClient::connect(endpoint).await?;
    let defaults = if ask == SetDefaultsParams::default() {
        client.get_defaults().await?
    } else {
        client.set_defaults(ask).await?
    };
    println!("{}", format_defaults(&defaults));
    Ok(())
}

/// A time from the command line, as unix seconds.
fn read_time(text: &str) -> Result<u64, String> {
    rustdm::when::parse_when(text, rustdm::when::now_unix(), &rustdm::when::local_zone())
}

async fn limits(
    endpoint: &IpcEndpoint,
    max_active: Option<usize>,
    max_speed: Option<u64>,
) -> CliResult {
    let mut client = DaemonClient::connect(endpoint).await?;
    let limits = if max_active.is_none() && max_speed.is_none() {
        client.get_limits().await?
    } else {
        client
            .set_limits(SetLimitsParams {
                max_active,
                max_bytes_per_sec: max_speed,
                ..Default::default()
            })
            .await?
    };
    println!("{}", format_limits(&limits));
    Ok(())
}

async fn list(endpoint: &IpcEndpoint) -> CliResult {
    let mut client = match DaemonClient::connect(endpoint).await {
        Err(ClientError::NotRunning) => {
            println!("rustdm is not running, so there are no background downloads.");
            return Ok(());
        }
        other => other?,
    };

    let downloads = client.list().await?;
    if downloads.is_empty() {
        println!("No downloads.");
        return Ok(());
    }

    println!(
        "{:<8} {:<10} {:<28} {:>12}  NAME",
        "ID", "STATUS", "PROGRESS", "SPEED"
    );
    for summary in &downloads {
        println!("{}", format_row(summary));
    }
    Ok(())
}

fn mcp_setup(action: McpAction) -> CliResult {
    use rustdm::mcp::connect;
    use rustdm::mcp::install::{self, Places, RealClaudeCli};
    let places = Places::from_env();
    let exe = install::this_rdm()?;
    // The setup starts `mcp install` in a window of its own, whose lines the
    // user reads. It starts `mcp files` hidden, where a wait would never end.
    let wait_to_be_read = matches!(action, McpAction::Install);
    let lines = match action {
        McpAction::Install => install::install(&places, &RealClaudeCli, &exe, &|file| {
            install::open_in_claude(&places, file)
        }),
        McpAction::Status => install::status_lines(&install::status(&places, &exe)),
        McpAction::Uninstall => install::uninstall(&places, &RealClaudeCli),
        McpAction::Files { to } => {
            let folder = match to {
                Some(folder) => {
                    connect::write_files(&folder, &exe)?;
                    folder
                }
                None => connect::ready_folder(&places, &exe)?,
            };
            vec![
                format!("The files and steps are in {}", folder.display()),
                "For an app that reads `mcpServers`:".to_string(),
                connect::config_text(&exe)?,
            ]
        }
    };
    for line in lines {
        println!("{line}");
    }
    if wait_to_be_read && rustdm::console::started_on_its_own_window() {
        rustdm::console::pause_before_closing();
    }
    Ok(())
}

async fn daemon_start(endpoint: &IpcEndpoint) -> CliResult {
    let ran_before = daemon_holds_lock(endpoint);
    let ping = start_daemon(endpoint).await?.ping().await?;
    // At login rustdm may run on from before, but its tray icon doesn't. One
    // that starts now brings its own.
    if cfg!(target_os = "linux") && ran_before {
        rustdm::tray::start_beside_daemon(endpoint);
    }
    println!("rustdm {} is running on {}", ping.version, endpoint);
    Ok(())
}

async fn daemon_status(endpoint: &IpcEndpoint) -> CliResult {
    let mut client = match DaemonClient::connect(endpoint).await {
        Err(ClientError::NotRunning) => {
            println!("rustdm is not running ({endpoint})");
            return Ok(());
        }
        other => other?,
    };

    let ping = client.ping().await?;
    let count = client.list().await?.len();
    println!(
        "rustdm {} is running on {} (up {}, {} downloads)",
        ping.version,
        endpoint,
        format_uptime(ping.uptime_secs),
        count
    );
    Ok(())
}

async fn daemon_stop(endpoint: &IpcEndpoint) -> CliResult {
    match DaemonClient::connect(endpoint).await {
        Err(ClientError::NotRunning) => {
            println!("rustdm is not running");
            return Ok(());
        }
        other => other?.shutdown().await?,
    }

    if !wait_until_stopped(endpoint).await {
        return Err(format!("rustdm did not exit within {STOP_TIMEOUT:?}").into());
    }
    println!("rustdm stopped");
    Ok(())
}

/// The daemon holds its lock until downloads have saved state and it exits.
/// False when it still does after `STOP_TIMEOUT`.
async fn wait_until_stopped(endpoint: &IpcEndpoint) -> bool {
    let deadline = Instant::now() + STOP_TIMEOUT;
    while daemon_holds_lock(endpoint) {
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(STOP_POLL_INTERVAL).await;
    }
    true
}

fn browser(action: BrowserAction) -> CliResult {
    let host = install::host_exe_path()?;
    match action {
        BrowserAction::Install => {
            if !host.is_file() {
                return Err(format!("{} not found; keep it next to rdm", host.display()).into());
            }
            let done = install::install(&host)?;
            if done.is_empty() {
                println!("No supported browser found; open Chrome or Edge once, then try again.");
            }
            for entry in &done {
                println!("Registered with {}", entry.browser);
            }
            let data_dir = rustdm::daemon::queue_store::default_data_dir();
            for browser in store::offer(&data_dir)? {
                println!(
                    "{} offers the rustdm extension when it next starts, if it isn't there yet",
                    browser.name()
                );
            }
            println!("Or add the extension yourself: {}", store::page());
        }
        BrowserAction::Uninstall => {
            let mut report = install::uninstall()?;
            for browser in Browser::ALL {
                if let Err(e) = store::withdraw(browser) {
                    report.problems.push(format!(
                        "{}: cannot take back the extension's offer: {e}",
                        browser.name()
                    ));
                }
            }
            for entry in &report.removed {
                println!("Removed from {}", entry.browser);
            }
            for problem in &report.problems {
                eprintln!("{problem}");
            }
            if !report.problems.is_empty() {
                return Err("some registrations could not be removed".into());
            }
        }
        BrowserAction::Status => {
            let host_state = if host.is_file() { "found" } else { "MISSING" };
            println!("Host: {} ({host_state})", host.display());
            for entry in install::status()? {
                println!("{}", install::describe(&entry, &host));
            }
        }
    }
    Ok(())
}

fn print_status(summary: &DownloadSummary) {
    println!("{}: {}", summary.id, status_label(summary.status));
}

fn is_daemon_id(target: &str) -> bool {
    target
        .strip_prefix("dl_")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn format_limits(limits: &DaemonLimits) -> String {
    format!(
        "Downloads at once: {}\nSpeed cap: {}",
        limits.max_active,
        format_speed_cap(limits.max_bytes_per_sec)
    )
}

fn format_defaults(defaults: &DownloadDefaults) -> String {
    format!(
        "Folder: {}\nConnections: {}\nSpeed cap per download: {}\nShow AI downloads: {}\nAsk where to save browser downloads: {}\nSort by file type: {}",
        defaults.folder.display(),
        defaults.connections,
        format_speed_cap(defaults.max_bytes_per_sec),
        on_off(defaults.show_claude_downloads),
        on_off(defaults.ask_where_to_save),
        on_off(defaults.sort_by_type),
    )
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

fn format_uptime(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_ids_are_dl_followed_by_digits() {
        assert!(is_daemon_id("dl_1"));
        assert!(is_daemon_id("dl_42"));
        assert!(!is_daemon_id("dl_"));
        assert!(!is_daemon_id("dl_4x"));
        assert!(!is_daemon_id("demo.bin.part.rdm"));
    }

    #[test]
    fn uptime_drops_empty_leading_units() {
        assert_eq!(format_uptime(9), "9s");
        assert_eq!(format_uptime(125), "2m 05s");
        assert_eq!(format_uptime(3723), "1h 02m 03s");
    }

    #[test]
    fn limits_show_unlimited_speed_in_words() {
        let limits = DaemonLimits {
            max_active: 3,
            max_bytes_per_sec: 0,
            speed_until: None,
            cap_before_ai: None,
        };
        assert_eq!(
            format_limits(&limits),
            "Downloads at once: 3\nSpeed cap: unlimited"
        );
    }

    #[test]
    fn the_progress_line_uses_binary_units_and_shows_percent_and_eta() {
        const MIB: u64 = 1024 * 1024;
        assert_eq!(
            progress_line(25 * MIB, Some(100 * MIB), 2 * MIB),
            "[rdm] 25.0 MiB / 100.0 MiB (25%)  2.0 MiB/s  ETA 37s"
        );
        assert_eq!(
            progress_line(25 * MIB, Some(100 * MIB), 0),
            "[rdm] 25.0 MiB / 100.0 MiB (25%)  -  ETA -"
        );
        assert_eq!(
            progress_line(3 * MIB, None, MIB),
            "[rdm] 3.0 MiB  1.0 MiB/s"
        );
    }

    #[test]
    fn defaults_print_folder_connections_and_speed_in_words() {
        assert_eq!(
            format_defaults(&DownloadDefaults {
                folder: "/dl".into(),
                connections: 8,
                max_bytes_per_sec: 0,
                show_claude_downloads: true,
                ask_before_ai_downloads: false,
                ai_slows_any_download: true,
                keep_awake: true,
                unpack_finished: false,
                ask_where_to_save: true,
                sort_by_type: false,
            }),
            "Folder: /dl\nConnections: 8\nSpeed cap per download: unlimited\nShow AI downloads: on\nAsk where to save browser downloads: on\nSort by file type: off"
        );
        assert_eq!(parse_on_off(" OFF "), Ok(false));
        assert!(parse_on_off("maybe").is_err());
    }
}
