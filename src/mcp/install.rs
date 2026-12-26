//! Setting the AI apps up to use rustdm (spec MCP1, section 6): Claude
//! Desktop's config files, Claude Code through its own `claude mcp` command,
//! the line to paste for Claude Code inside WSL, and the other apps' files
//! (`super::apps`). Every file is backed up before it changes; one that is not
//! valid JSON is left alone.

use super::{apps, connect, extension};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// The name rustdm is set up under.
pub const SERVER_NAME: &str = "rustdm";
/// Claude Code asks every time before this action, even after "always allow".
pub const ASK_RULE: &str = "mcp__rustdm__allow_download";
/// The tool the other apps are told to ask about every time.
pub const ASK_RULE_TOOL: &str = "allow_download";
const DESKTOP_FILE: &str = "claude_desktop_config.json";
const BACKUP_ENDING: &str = ".rdm-backup";

/// This `rdm`'s full path, as Claude should run it.
pub fn this_rdm() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let real = std::fs::canonicalize(&exe).unwrap_or(exe);
    Ok(crate::daemon::ai_rules::without_verbatim_prefix(&real))
}

/// Where Claude keeps its files on this machine.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub appdata: Option<PathBuf>,
    pub local_appdata: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    /// Codex's folder when `CODEX_HOME` moves it from `~/.codex`.
    pub codex_home: Option<PathBuf>,
}

impl Places {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        Self {
            appdata: var("APPDATA"),
            local_appdata: var("LOCALAPPDATA"),
            user_profile: var("USERPROFILE").or_else(|| var("HOME")),
            codex_home: var("CODEX_HOME"),
        }
    }

    /// Claude Desktop's config files: the usual one and the Microsoft Store
    /// build's, each where its Claude folder exists.
    pub fn desktop_files(&self) -> Vec<PathBuf> {
        self.desktop_folders()
            .into_iter()
            .map(|folder| folder.join(DESKTOP_FILE))
            .collect()
    }

    /// Claude Desktop's own folders (its config file and extensions are in them).
    pub fn desktop_folders(&self) -> Vec<PathBuf> {
        let mut folders = Vec::new();
        if let Some(appdata) = &self.appdata {
            folders.push(appdata.join("Claude"));
        }
        if let Some(local) = &self.local_appdata {
            if let Ok(entries) = std::fs::read_dir(local.join("Packages")) {
                let mut store: Vec<PathBuf> = entries
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("Claude_"))
                    .map(|e| e.path().join("LocalCache").join("Roaming").join("Claude"))
                    .collect();
                store.sort();
                folders.extend(store);
            }
        }
        folders
            .into_iter()
            .filter(|folder| folder.is_dir())
            .collect()
    }

    /// Claude Desktop's program: where its older installer puts it, else the
    /// command its Windows app package adds for this user.
    pub fn claude_desktop_exe(&self) -> Option<PathBuf> {
        let local = self.local_appdata.as_ref()?;
        let installed = local.join("AnthropicClaude").join("claude.exe");
        if installed.is_file() {
            return Some(installed);
        }
        let command = local
            .join("Microsoft")
            .join("WindowsApps")
            .join("claude-desktop.exe");
        // A package's command is a link only Windows can follow, so ask
        // whether the link itself is there.
        std::fs::symlink_metadata(&command)
            .is_ok()
            .then_some(command)
    }

    fn code_settings(&self) -> Option<PathBuf> {
        Some(
            self.user_profile
                .as_ref()?
                .join(".claude")
                .join("settings.json"),
        )
    }

    fn code_config(&self) -> Option<PathBuf> {
        Some(self.user_profile.as_ref()?.join(".claude.json"))
    }
}

/// The `claude` to run off Windows. Its installer puts it in `~/.local/bin`,
/// which a program started from the app menu often doesn't have on its PATH.
fn claude_program(home: Option<PathBuf>, on_path: bool) -> PathBuf {
    home.filter(|_| !on_path)
        .map(|home| home.join(".local/bin/claude"))
        .filter(|program| program.is_file())
        .unwrap_or_else(|| PathBuf::from("claude"))
}

/// Claude Code's own command line.
pub trait ClaudeCli {
    fn on_path(&self) -> bool;
    fn run(&self, args: &[&str]) -> Result<String, String>;
}

/// Runs the real `claude` (through `cmd` on Windows, where it is `claude.cmd`).
pub struct RealClaudeCli;

impl ClaudeCli for RealClaudeCli {
    fn on_path(&self) -> bool {
        self.run(&["--version"]).is_ok()
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        let mut command = if cfg!(windows) {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "claude"]);
            c
        } else {
            let on_path = crate::terminal::on_path("claude");
            std::process::Command::new(claude_program(crate::dirs::home_dir(), on_path))
        };
        let out = command.args(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiApp {
    Desktop,
    Code,
    Codex,
    Cursor,
    Antigravity,
}

impl AiApp {
    pub const ALL: [AiApp; 5] = [
        AiApp::Desktop,
        AiApp::Code,
        AiApp::Codex,
        AiApp::Cursor,
        AiApp::Antigravity,
    ];

    pub fn name(self) -> &'static str {
        match self {
            AiApp::Desktop => "Claude Desktop",
            AiApp::Code => "Claude Code",
            AiApp::Codex => "Codex",
            AiApp::Cursor => "Cursor",
            AiApp::Antigravity => "Antigravity",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceState {
    /// Claude has no rustdm entry (or is not installed here).
    NotSetUp,
    /// rustdm is set up for this `rdm`.
    SetUp,
    /// rustdm is set up for another `rdm`, such as one that moved.
    Stale { path: String },
    /// The file could not be read.
    Unreadable { why: String },
    /// The app is not on this computer.
    NotInstalled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceReport {
    pub app: AiApp,
    pub file: Option<PathBuf>,
    pub state: PlaceState,
}

impl PlaceReport {
    /// Whether the app is on this computer. A file is named only where its
    /// app's folder was found; Claude Code has no folder of its own to go by,
    /// so there the file itself must exist.
    pub fn app_is_here(&self) -> bool {
        self.file
            .as_ref()
            .is_some_and(|file| self.app != AiApp::Code || file.exists())
    }

    /// rustdm is an extension of Claude Desktop, which only Claude Desktop
    /// can remove: found in its folder, not in its config file.
    pub fn is_extension(&self) -> bool {
        self.app == AiApp::Desktop
            && matches!(self.state, PlaceState::SetUp | PlaceState::Stale { .. })
            && self
                .file
                .as_ref()
                .is_some_and(|f| !f.ends_with(DESKTOP_FILE))
    }
}

/// A JSON file's text as a value: a UTF-8 BOM (Notepad adds one) is skipped,
/// and an empty file is `{}`.
pub fn read_json(bytes: &[u8]) -> Result<Value, String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(bytes) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => Err("not a JSON object".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

fn object<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Map<String, Value>> {
    let map = value.as_object_mut()?;
    let entry = map.entry(key).or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    entry.as_object_mut()
}

/// The parts rustdm changes must be what Claude expects; anything else means
/// the file is not one rustdm understands, and it is left alone.
fn check_shape(value: &Value) -> Result<(), String> {
    let wrong = |what: &str| Err(format!("{what} is not what Claude writes there"));
    match value.get("mcpServers") {
        Some(servers) if !servers.is_object() => return wrong("mcpServers"),
        _ => {}
    }
    match value.get("permissions") {
        Some(p) if !p.is_object() => wrong("permissions"),
        Some(p) if p.get("ask").is_some_and(|a| !a.is_array()) => wrong("permissions.ask"),
        _ => Ok(()),
    }
}

pub fn without_server(mut config: Value) -> Value {
    if let Some(servers) = config.get_mut("mcpServers").and_then(Value::as_object_mut) {
        servers.remove(SERVER_NAME);
    }
    config
}

/// The command `mcpServers.rustdm` runs, if there is one.
pub fn server_command(config: &Value) -> Option<String> {
    config
        .get("mcpServers")?
        .get(SERVER_NAME)?
        .get("command")?
        .as_str()
        .map(str::to_string)
}

/// Claude Code settings with `permissions.ask` holding the rule once.
pub fn with_ask_rule(mut settings: Value) -> Value {
    if let Some(permissions) = object(&mut settings, "permissions") {
        let ask = permissions.entry("ask").or_insert_with(|| json!([]));
        if !ask.is_array() {
            *ask = json!([]);
        }
        let list = ask.as_array_mut().expect("made an array above");
        if !list.iter().any(|r| r == ASK_RULE) {
            list.push(json!(ASK_RULE));
        }
    }
    settings
}

pub fn without_ask_rule(mut settings: Value) -> Value {
    if let Some(ask) = settings
        .get_mut("permissions")
        .and_then(|p| p.get_mut("ask"))
        .and_then(Value::as_array_mut)
    {
        ask.retain(|r| r != ASK_RULE);
    }
    settings
}

/// `C:\Users\u\rdm.exe` as WSL sees it: `/mnt/c/Users/u/rdm.exe`.
pub fn wsl_path(exe: &Path) -> Option<String> {
    let text = exe.to_string_lossy().replace('\\', "/");
    let mut chars = text.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str().strip_prefix(':')?;
    Some(format!("/mnt/{}{rest}", drive.to_ascii_lowercase()))
}

pub(super) fn same_program(a: &str, b: &Path) -> bool {
    let b = b.to_string_lossy();
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// Change a JSON file: back it up, apply `change`, write it back. A file that
/// is not valid JSON is not touched. Returns whether it changed.
pub(super) fn update_json_file(
    file: &Path,
    change: impl FnOnce(Value) -> Value,
) -> Result<bool, String> {
    let old = match std::fs::read(file) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let before = read_json(old.as_deref().unwrap_or_default())?;
    check_shape(&before)?;
    let after = change(before.clone());
    if old.is_some() && after == before {
        return Ok(false);
    }
    let text = serde_json::to_string_pretty(&after).map_err(|e| e.to_string())?;
    replace_file(file, old.as_deref(), &(text + "\n"))?;
    Ok(true)
}

/// Write `text` as `file`, after backing up `old` (what the file held).
pub(super) fn replace_file(file: &Path, old: Option<&[u8]>, text: &str) -> Result<(), String> {
    // The first backup is the user's own file; later changes keep it.
    let backup = PathBuf::from(format!("{}{BACKUP_ENDING}", file.display()));
    if let Some(bytes) = old.filter(|_| !backup.exists()) {
        std::fs::write(&backup, bytes).map_err(|e| e.to_string())?;
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    // A link to the real file, as people who keep their settings in one place
    // have, stays a link.
    let real = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    // Written beside it, then moved over it: a crash never leaves half a file.
    let fresh = PathBuf::from(format!("{}.rdm-new", real.display()));
    // Its rights stay as they are: it may be readable by its owner only.
    let written = std::fs::File::create(&fresh).and_then(|mut out| {
        if let Ok(about) = std::fs::metadata(&real) {
            std::fs::set_permissions(&fresh, about.permissions())?;
        }
        std::io::Write::write_all(&mut out, text.as_bytes())
    });
    written
        .and_then(|()| std::fs::rename(&fresh, &real))
        .map_err(|e| {
            let _ = std::fs::remove_file(&fresh);
            e.to_string()
        })
}

pub(super) fn read_file_json(file: &Path) -> Result<Option<Value>, String> {
    match std::fs::read(file) {
        Ok(bytes) => read_json(&bytes).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn state_of(file: &Path, exe: &Path) -> PlaceState {
    match read_file_json(file) {
        Err(why) => PlaceState::Unreadable { why },
        Ok(config) => match config.as_ref().and_then(server_command) {
            None => PlaceState::NotSetUp,
            Some(path) if same_program(&path, exe) => PlaceState::SetUp,
            Some(path) => PlaceState::Stale { path },
        },
    }
}

/// The rustdm extension if Claude Desktop has it, else the old config entry.
fn desktop_report(folder: &Path, exe: &Path) -> PlaceReport {
    let (file, state) = match extension::installed_command(folder) {
        Some(path) if same_program(&path, exe) => (folder.to_path_buf(), PlaceState::SetUp),
        Some(path) => (folder.to_path_buf(), PlaceState::Stale { path }),
        None => {
            let file = folder.join(DESKTOP_FILE);
            let state = state_of(&file, exe);
            (file, state)
        }
    };
    PlaceReport {
        app: AiApp::Desktop,
        file: Some(file),
        state,
    }
}

/// Where rustdm is set up, for each Claude app.
pub fn status(places: &Places, exe: &Path) -> Vec<PlaceReport> {
    let mut reports: Vec<PlaceReport> = places
        .desktop_folders()
        .into_iter()
        .map(|folder| desktop_report(&folder, exe))
        .collect();
    if reports.is_empty() {
        reports.push(PlaceReport {
            app: AiApp::Desktop,
            file: None,
            state: PlaceState::NotSetUp,
        });
    }
    let code = places.code_config();
    reports.push(PlaceReport {
        app: AiApp::Code,
        state: code
            .as_deref()
            .map_or(PlaceState::NotSetUp, |file| state_of(file, exe)),
        file: code,
    });
    reports.extend(apps::status(places, exe));
    reports
}

/// Opens a file the way a double-click would.
pub type Open<'a> = &'a dyn Fn(&Path) -> std::io::Result<()>;

/// Hand `file` (rustdm.mcpb) to Claude Desktop, which then asks to install
/// it. Windows does not tie `.mcpb` to Claude, so Claude's own program is
/// given the file; without one, the caller says how to add it by hand.
pub fn open_in_claude(places: &Places, file: &Path) -> std::io::Result<()> {
    if !cfg!(windows) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no Claude Desktop here",
        ));
    }
    let started = start_claude(places, Some(file));
    if started.is_err() {
        // The steps by hand ask for this file, so have it ready on screen.
        let _ = crate::tui::open_folder::open_folder(file);
    }
    started
}

/// Start Claude Desktop, or bring it to the front, with `file` if given.
pub fn start_claude(places: &Places, file: Option<&Path>) -> std::io::Result<()> {
    let claude = places.claude_desktop_exe().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Claude Desktop's program was not found",
        )
    })?;
    // Nothing printed: the dashboard may be drawing on this console. Not
    // waited for: when Claude was closed, this starts it.
    std::process::Command::new(claude)
        .args(file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
}

/// Claude Desktop gets rustdm as an extension (which shows rustdm's icon):
/// `rustdm.mcpb` is made beside `rdm` and opened, and Claude Desktop asks to
/// install it. The config-file entry of older setups goes, so rustdm is not
/// there twice.
pub fn install_desktop(places: &Places, exe: &Path, open: Open) -> Vec<String> {
    let folders = places.desktop_folders();
    if folders.is_empty() {
        return vec!["Claude Desktop: not found on this computer.".to_string()];
    }
    let mut lines: Vec<String> = folders
        .iter()
        .map(|folder| folder.join(DESKTOP_FILE))
        .filter(|file| file.exists())
        .filter_map(|file| match update_json_file(&file, without_server) {
            Ok(true) => Some(format!(
                "Claude Desktop: took the old rustdm entry out of {}",
                file.display()
            )),
            Ok(false) => None,
            Err(why) => Some(format!(
                "Claude Desktop: {} could not be read ({why}); left as it is.",
                file.display()
            )),
        })
        .collect();
    let installed: Vec<Option<String>> = folders
        .iter()
        .map(|folder| extension::installed_command(folder))
        .collect();
    if installed
        .iter()
        .all(|path| path.as_deref().is_some_and(|path| same_program(path, exe)))
    {
        lines.push("Claude Desktop: rustdm is installed.".to_string());
        return lines;
    }
    let other = installed
        .iter()
        .flatten()
        .find(|path| !same_program(path, exe));
    match other {
        Some(old) => lines.extend(replace_extension(places, exe, old)),
        None => lines.extend(offer_extension(places, exe, open)),
    }
    lines
}

/// Claude Desktop's rustdm runs another rdm (rustdm moved, or an older
/// copy). Claude Desktop refuses a second rustdm, so say how to swap it.
fn replace_extension(places: &Places, exe: &Path, old: &str) -> Vec<String> {
    let mut lines = vec![format!(
        "Claude Desktop: its rustdm extension still runs {old}, not this rustdm."
    )];
    if let Err(why) = connect::ready_folder(places, exe) {
        lines.push(format!("  The extension file could not be made ({why})."));
    }
    lines.push(
        "  In Claude Desktop, remove rustdm under Settings → Extensions, then set it up again: `rdm mcp install`, or Settings → AI apps in the dashboard."
            .to_string(),
    );
    lines
}

/// Open `rustdm.mcpb` in Claude Desktop, and say how to add it by hand:
/// whether Claude Desktop shows its window can't be known here.
fn offer_extension(places: &Places, exe: &Path, open: Open) -> Vec<String> {
    let bundle = match connect::ready_folder(places, exe) {
        Ok(folder) => folder.join(extension::BUNDLE_FILE),
        Err(why) => {
            return vec![format!(
                "Claude Desktop: the extension file could not be made ({why})."
            )]
        }
    };
    let by_hand = connect::claude_desktop_steps(&bundle);
    match open(&bundle) {
        Ok(()) => vec![
            "Claude Desktop: click Install in the window it shows.".to_string(),
            format!("  No window? {by_hand}"),
        ],
        Err(_) => vec![
            "Claude Desktop: one step is left to do by hand.".to_string(),
            format!("  {by_hand}"),
        ],
    }
}

pub fn install_code(places: &Places, cli: &dyn ClaudeCli, exe: &Path) -> Vec<String> {
    let exe_text = exe.to_string_lossy().to_string();
    if !cli.on_path() {
        return vec![
            "Claude Code: `claude` was not found. To set it up, run:".to_string(),
            format!("  claude mcp add --scope user {SERVER_NAME} -- \"{exe_text}\" mcp"),
            format!("  and add \"{ASK_RULE}\" to permissions.ask in ~/.claude/settings.json"),
        ];
    }
    let _ = cli.run(&["mcp", "remove", "--scope", "user", SERVER_NAME]);
    let added = cli.run(&[
        "mcp",
        "add",
        "--scope",
        "user",
        SERVER_NAME,
        "--",
        &exe_text,
        "mcp",
    ]);
    let mut lines = vec![match added {
        Ok(_) => "Claude Code: set up for every project.".to_string(),
        Err(why) => format!("Claude Code: `claude mcp add` failed ({why})."),
    }];
    if let Some(settings) = places.code_settings() {
        lines.push(match update_json_file(&settings, with_ask_rule) {
            Ok(_) => "Claude Code: asks every time before allow_download.".to_string(),
            Err(why) => format!(
                "Claude Code: {} could not be read ({why}); add \"{ASK_RULE}\" to permissions.ask yourself.",
                settings.display()
            ),
        });
    }
    lines
}

/// The line to paste for Claude Code inside WSL, which Windows cannot reach.
pub fn wsl_lines(exe: &Path) -> Vec<String> {
    match wsl_path(exe) {
        Some(path) => vec![
            "Claude Code in WSL: run this inside WSL:".to_string(),
            format!("  claude mcp add --scope user {SERVER_NAME} -- {path} mcp"),
            format!("  and add \"{ASK_RULE}\" to permissions.ask in ~/.claude/settings.json"),
        ],
        None => Vec::new(),
    }
}

/// Set up every Claude app found.
pub fn install(places: &Places, cli: &dyn ClaudeCli, exe: &Path, open: Open) -> Vec<String> {
    let mut lines = install_desktop(places, exe, open);
    lines.extend(install_code(places, cli, exe));
    lines.extend(apps::install_all(places, exe));
    if let Ok(folder) = connect::ready_folder(places, exe) {
        lines.push(format!(
            "Another AI app: the files and steps are in {}",
            folder.display()
        ));
    }
    if cfg!(windows) {
        lines.extend(wsl_lines(exe));
    }
    lines
}

pub fn uninstall_desktop(places: &Places) -> Vec<String> {
    let mut lines = remove_desktop_entries(places);
    if has_extension(places) {
        lines.push("Claude Desktop: remove rustdm under Settings → Extensions.".to_string());
    }
    lines
}

/// `uninstall_desktop` for the dashboard: when rustdm is an extension, `start`
/// opens Claude Desktop, where the user removes it.
pub fn remove_from_desktop(
    places: &Places,
    start: &dyn Fn() -> std::io::Result<()>,
) -> Vec<String> {
    let mut lines = remove_desktop_entries(places);
    if has_extension(places) {
        let first = match start() {
            Ok(()) => "Claude Desktop is opening. Remove rustdm there",
            Err(_) => "Open Claude Desktop and remove rustdm there",
        };
        lines.push(format!("{first}: Settings > Extensions."));
    }
    lines
}

/// Claude Desktop removes its own extensions.
fn has_extension(places: &Places) -> bool {
    let folders = places.desktop_folders();
    folders
        .iter()
        .any(|folder| extension::installed_command(folder).is_some())
}

/// Take rustdm out of Claude Desktop's config files.
fn remove_desktop_entries(places: &Places) -> Vec<String> {
    places
        .desktop_folders()
        .iter()
        .map(|folder| folder.join(DESKTOP_FILE))
        .filter(|file| file.exists())
        .filter_map(|file| match update_json_file(&file, without_server) {
            Ok(true) => Some(format!("Claude Desktop: removed from {}", file.display())),
            Ok(false) => None,
            Err(why) => Some(format!(
                "Claude Desktop: {} could not be read ({why}); left as it is.",
                file.display()
            )),
        })
        .collect()
}

pub fn uninstall_code(places: &Places, cli: &dyn ClaudeCli) -> Vec<String> {
    let mut lines = Vec::new();
    if cli.on_path() {
        lines.push(
            match cli.run(&["mcp", "remove", "--scope", "user", SERVER_NAME]) {
                Ok(_) => "Claude Code: removed.".to_string(),
                Err(_) => "Claude Code: was not set up.".to_string(),
            },
        );
    }
    if let Some(settings) = places.code_settings().filter(|f| f.exists()) {
        if let Err(why) = update_json_file(&settings, without_ask_rule) {
            lines.push(format!(
                "Claude Code: {} could not be read ({why}).",
                settings.display()
            ));
        }
    }
    lines
}

pub fn uninstall(places: &Places, cli: &dyn ClaudeCli) -> Vec<String> {
    let mut lines = uninstall_desktop(places);
    lines.extend(uninstall_code(places, cli));
    lines.extend(apps::uninstall_all(places));
    lines
}

/// One line per place for `rdm mcp status`.
pub fn status_lines(reports: &[PlaceReport]) -> Vec<String> {
    reports
        .iter()
        .map(|r| {
            let state = match &r.state {
                PlaceState::NotSetUp => "not set up".to_string(),
                PlaceState::SetUp => "set up for this rdm".to_string(),
                PlaceState::Stale { path } => {
                    format!("out of date (points to {path}); run `rdm mcp install`")
                }
                PlaceState::Unreadable { why } => format!("could not be read ({why})"),
                PlaceState::NotInstalled => "not on this computer".to_string(),
            };
            match &r.file {
                Some(file) => format!("{}: {state} ({})", r.app.name(), file.display()),
                None => format!("{}: {state}", r.app.name()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeCli {
        present: bool,
        calls: RefCell<Vec<Vec<String>>>,
    }

    impl FakeCli {
        fn new(present: bool) -> Self {
            Self {
                present,
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl ClaudeCli for FakeCli {
        fn on_path(&self) -> bool {
            self.present
        }
        fn run(&self, args: &[&str]) -> Result<String, String> {
            self.calls
                .borrow_mut()
                .push(args.iter().map(|a| a.to_string()).collect());
            Ok(String::new())
        }
    }

    struct Home {
        _dir: tempfile::TempDir,
        places: Places,
        desktop: PathBuf,
        store: PathBuf,
        /// A real `rdm.exe` path, so the extension can be written beside it.
        rdm: PathBuf,
    }

    impl Home {
        fn bundle(&self) -> PathBuf {
            let local = self.places.local_appdata.clone().unwrap();
            local
                .join("rustdm")
                .join(connect::FILES_FOLDER)
                .join(extension::BUNDLE_FILE)
        }
    }

    /// A Windows-like home with Claude Desktop and its Store build installed.
    fn home() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let appdata = dir.path().join("Roaming");
        let local = dir.path().join("Local");
        let desktop_folder = appdata.join("Claude");
        let store_folder = local
            .join("Packages")
            .join("Claude_pzs8sxrjxfjjc")
            .join("LocalCache")
            .join("Roaming")
            .join("Claude");
        std::fs::create_dir_all(&desktop_folder).unwrap();
        std::fs::create_dir_all(&store_folder).unwrap();
        let rdm_folder = dir.path().join("rustdm");
        std::fs::create_dir_all(&rdm_folder).unwrap();
        let places = Places {
            appdata: Some(appdata),
            local_appdata: Some(local),
            user_profile: Some(dir.path().join("user")),
            codex_home: None,
        };
        Home {
            desktop: desktop_folder.join(DESKTOP_FILE),
            store: store_folder.join(DESKTOP_FILE),
            rdm: rdm_folder.join("rdm.exe"),
            places,
            _dir: dir,
        }
    }

    fn exe() -> PathBuf {
        PathBuf::from(r"C:\Tools\rustdm\rdm.exe")
    }

    fn read(file: &Path) -> Value {
        read_json(&std::fs::read(file).unwrap()).unwrap()
    }

    /// Records what it was asked to open.
    #[derive(Default)]
    struct FakeOpen {
        opened: RefCell<Vec<PathBuf>>,
        fails: bool,
    }

    impl FakeOpen {
        fn open(&self, path: &Path) -> std::io::Result<()> {
            self.opened.borrow_mut().push(path.to_path_buf());
            if self.fails {
                Err(std::io::Error::other("no Claude Desktop"))
            } else {
                Ok(())
            }
        }
    }

    fn install_desktop_with(h: &Home, open: &FakeOpen) -> Vec<String> {
        install_desktop(&h.places, &h.rdm, &|p| open.open(p))
    }

    /// The rustdm extension, as Claude Desktop keeps it once installed.
    fn installed_extension(claude_folder: &Path, rdm: &Path) {
        let folder = claude_folder
            .join("Claude Extensions")
            .join("local.mcpb.chinthanasathyajith.rustdm");
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = crate::mcp::extension::manifest(rdm);
        std::fs::write(folder.join("manifest.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn claude_desktop_is_found_where_its_installer_puts_it() {
        let h = home();
        assert_eq!(h.places.claude_desktop_exe(), None);
        let folder = h
            .places
            .local_appdata
            .clone()
            .unwrap()
            .join("AnthropicClaude");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("claude.exe"), b"").unwrap();
        assert_eq!(
            h.places.claude_desktop_exe(),
            Some(folder.join("claude.exe"))
        );
        assert_eq!(Places::default().claude_desktop_exe(), None);
    }

    #[test]
    fn claude_desktop_from_its_app_package_is_found_by_its_command() {
        let h = home();
        let local = h.places.local_appdata.clone().unwrap();
        let folder = local.join("Microsoft").join("WindowsApps");
        std::fs::create_dir_all(&folder).unwrap();
        let command = folder.join("claude-desktop.exe");
        std::fs::write(&command, b"").unwrap();
        assert_eq!(h.places.claude_desktop_exe(), Some(command));
    }

    #[test]
    fn install_makes_the_extension_opens_it_and_says_how_to_add_it_by_hand() {
        let h = home();
        let open = FakeOpen::default();
        let lines = install_desktop_with(&h, &open);
        let bundle = h.bundle();
        assert!(bundle.is_file());
        assert_eq!(*open.opened.borrow(), vec![bundle.clone()]);
        assert!(
            lines.iter().any(|l| l.contains("click Install")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("No window?") && l.contains(&bundle.display().to_string())),
            "{lines:?}"
        );
    }

    #[test]
    fn the_extension_file_is_made_in_the_users_rustdm_folder_not_beside_rdm() {
        // rdm may sit in Program Files, where a user can't write.
        let h = home();
        install_desktop_with(&h, &FakeOpen::default());
        let local = h.places.local_appdata.clone().unwrap();
        assert!(local
            .join("rustdm")
            .join("ai-apps")
            .join("rustdm.mcpb")
            .is_file());
        assert!(!h.rdm.with_file_name("ai-apps").exists());
    }

    #[test]
    fn install_removes_the_old_entry_and_keeps_the_rest() {
        let h = home();
        let old =
            r#"{"mcpServers":{"other":{"command":"x"},"rustdm":{"command":"old"}},"theme":"dark"}"#;
        std::fs::write(&h.desktop, old).unwrap();
        install_desktop_with(&h, &FakeOpen::default());
        let config = read(&h.desktop);
        assert_eq!(config["mcpServers"]["other"]["command"], "x");
        assert_eq!(config["theme"], "dark");
        assert!(server_command(&config).is_none());
        let backup = format!("{}{BACKUP_ENDING}", h.desktop.display());
        assert_eq!(std::fs::read_to_string(backup).unwrap(), old);
    }

    #[test]
    fn an_extension_that_already_runs_this_rdm_is_not_opened_again() {
        let h = home();
        for file in [&h.desktop, &h.store] {
            installed_extension(file.parent().unwrap(), &h.rdm);
        }
        let open = FakeOpen::default();
        let lines = install_desktop_with(&h, &open);
        assert!(open.opened.borrow().is_empty());
        assert_eq!(
            lines,
            vec!["Claude Desktop: rustdm is installed.".to_string()]
        );
    }

    #[test]
    fn an_extension_for_another_rdm_is_named_with_the_steps_to_replace_it() {
        let h = home();
        installed_extension(h.desktop.parent().unwrap(), Path::new(r"D:\old\rdm.exe"));
        let open = FakeOpen::default();
        let lines = install_desktop_with(&h, &open);
        // Claude Desktop refuses a second rustdm, so nothing is opened yet.
        assert!(open.opened.borrow().is_empty());
        assert!(h.bundle().is_file(), "made ready");
        let text = lines.join("\n");
        assert!(text.contains(r"D:\old\rdm.exe"), "{text}");
        assert!(text.contains("Settings → Extensions"), "{text}");
        assert!(text.contains("rdm mcp install"), "{text}");
    }

    #[test]
    fn when_the_extension_cannot_be_opened_only_the_steps_by_hand_are_given() {
        let h = home();
        let open = FakeOpen {
            fails: true,
            ..FakeOpen::default()
        };
        let lines = install_desktop_with(&h, &open);
        let bundle = h.bundle();
        assert!(
            lines
                .iter()
                .any(|l| l.contains(&format!("choose {}", bundle.display()))),
            "{lines:?}"
        );
        assert!(!lines.join(" ").contains("click Install"), "{lines:?}");
    }

    #[test]
    fn a_file_that_is_not_json_is_left_alone_and_named() {
        let h = home();
        std::fs::write(&h.desktop, "{ not json").unwrap();
        let lines = install_desktop_with(&h, &FakeOpen::default());
        assert_eq!(std::fs::read_to_string(&h.desktop).unwrap(), "{ not json");
        assert!(
            lines.iter().any(|l| l.contains("could not be read")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_notepad_file_with_a_bom_is_read_and_written_back_without_it() {
        let h = home();
        std::fs::write(
            &h.desktop,
            b"\xEF\xBB\xBF{\"mcpServers\":{\"rustdm\":{\"command\":\"old\"}}}",
        )
        .unwrap();
        install_desktop_with(&h, &FakeOpen::default());
        let bytes = std::fs::read(&h.desktop).unwrap();
        assert!(!bytes.starts_with(b"\xEF\xBB\xBF"));
        assert!(server_command(&read(&h.desktop)).is_none());
    }

    #[test]
    fn no_claude_desktop_says_so() {
        let places = Places::default();
        let open = FakeOpen::default();
        assert_eq!(
            install_desktop(&places, &exe(), &|p| open.open(p)),
            vec!["Claude Desktop: not found on this computer.".to_string()]
        );
        assert!(open.opened.borrow().is_empty());
    }

    #[test]
    fn claude_is_found_in_its_own_folder_when_the_path_lacks_it() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join(".local/bin/claude");
        let find = |on_path| claude_program(Some(home.path().to_path_buf()), on_path);
        assert_eq!(find(false), Path::new("claude"));
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "").unwrap();
        assert_eq!(find(false), own);
        assert_eq!(find(true), Path::new("claude"));
    }

    #[test]
    fn claude_code_is_set_up_through_its_own_command_with_the_ask_rule_once() {
        let h = home();
        let cli = FakeCli::new(true);
        install_code(&h.places, &cli, &exe());
        install_code(&h.places, &cli, &exe());
        let calls = cli.calls.borrow();
        assert_eq!(calls[0], ["mcp", "remove", "--scope", "user", "rustdm"]);
        assert_eq!(
            calls[1],
            [
                "mcp",
                "add",
                "--scope",
                "user",
                "rustdm",
                "--",
                r"C:\Tools\rustdm\rdm.exe",
                "mcp"
            ]
        );
        let settings = read(&h.places.code_settings().unwrap());
        assert_eq!(settings["permissions"]["ask"], json!([ASK_RULE]));
    }

    #[test]
    fn without_claude_on_the_path_the_steps_are_printed() {
        let h = home();
        let lines = install_code(&h.places, &FakeCli::new(false), &exe());
        assert!(
            lines[1]
                .contains(r#"claude mcp add --scope user rustdm -- "C:\Tools\rustdm\rdm.exe" mcp"#),
            "{lines:?}"
        );
    }

    #[test]
    fn the_wsl_line_points_at_the_windows_rdm() {
        assert_eq!(
            wsl_lines(&exe())[1],
            "  claude mcp add --scope user rustdm -- /mnt/c/Tools/rustdm/rdm.exe mcp"
        );
        assert!(wsl_lines(Path::new("/usr/bin/rdm")).is_empty());
    }

    #[test]
    fn status_reads_the_extension_and_still_sees_an_old_entry() {
        let h = home();
        installed_extension(h.desktop.parent().unwrap(), &h.rdm);
        std::fs::write(
            &h.store,
            r#"{"mcpServers":{"rustdm":{"command":"D:\\old\\rdm.exe"}}}"#,
        )
        .unwrap();
        let reports = status(&h.places, &h.rdm);
        assert_eq!(reports[0].state, PlaceState::SetUp);
        assert_eq!(
            reports[1].state,
            PlaceState::Stale {
                path: r"D:\old\rdm.exe".to_string()
            }
        );
        assert_eq!(reports[2].app, AiApp::Code);
        assert_eq!(reports[2].state, PlaceState::NotSetUp);
    }

    #[test]
    fn an_extension_for_a_moved_rdm_is_out_of_date() {
        let h = home();
        installed_extension(h.desktop.parent().unwrap(), Path::new(r"D:\old\rdm.exe"));
        assert_eq!(
            status(&h.places, &h.rdm)[0].state,
            PlaceState::Stale {
                path: r"D:\old\rdm.exe".to_string()
            }
        );
    }

    #[test]
    fn uninstall_removes_only_rustdm_and_says_where_the_extension_goes() {
        let h = home();
        std::fs::write(
            &h.desktop,
            r#"{"mcpServers":{"other":{"command":"x"},"rustdm":{"command":"old"}}}"#,
        )
        .unwrap();
        installed_extension(h.desktop.parent().unwrap(), &h.rdm);
        let cli = FakeCli::new(true);
        install_code(&h.places, &cli, &h.rdm);
        let settings = h.places.code_settings().unwrap();
        let mut kept = read(&settings);
        kept["permissions"]["ask"]
            .as_array_mut()
            .unwrap()
            .push(json!("Bash(rm:*)"));
        std::fs::write(&settings, kept.to_string()).unwrap();

        let lines = uninstall(&h.places, &cli);
        let config = read(&h.desktop);
        assert!(server_command(&config).is_none());
        assert_eq!(config["mcpServers"]["other"]["command"], "x");
        assert_eq!(read(&settings)["permissions"]["ask"], json!(["Bash(rm:*)"]));
        assert_eq!(
            cli.calls.borrow().last().unwrap(),
            &["mcp", "remove", "--scope", "user", "rustdm"]
        );
        assert!(
            lines.iter().any(|l| l.contains("Settings → Extensions")),
            "{lines:?}"
        );
    }

    #[test]
    fn removing_the_extension_opens_claude_desktop_and_says_where_it_is() {
        let h = home();
        let opened = std::cell::Cell::new(0);
        let start = || {
            opened.set(opened.get() + 1);
            Ok(())
        };
        // Only in the config file: rustdm takes itself out.
        std::fs::write(&h.desktop, r#"{"mcpServers":{"rustdm":{"command":"x"}}}"#).unwrap();
        let lines = remove_from_desktop(&h.places, &start);
        assert!(lines[0].contains("removed from"), "{lines:?}");
        assert_eq!(opened.get(), 0);

        installed_extension(h.desktop.parent().unwrap(), &h.rdm);
        let lines = remove_from_desktop(&h.places, &start);
        assert_eq!(
            lines,
            ["Claude Desktop is opening. Remove rustdm there: Settings > Extensions."]
        );
        assert_eq!(opened.get(), 1);

        let fails = || Err(std::io::Error::other("no Claude Desktop"));
        let lines = remove_from_desktop(&h.places, &fails);
        assert_eq!(
            lines,
            ["Open Claude Desktop and remove rustdm there: Settings > Extensions."]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_config_stays_a_link_and_keeps_its_rights() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.json"), dir.path().join("config.json"));
        std::fs::write(&real, "{}").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        replace_file(&link, Some(b"{}"), r#"{"a":1}"#).unwrap();

        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), r#"{"a":1}"#);
        let mode = std::fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_wrong_shape_is_left_alone_and_named() {
        let h = home();
        std::fs::write(&h.desktop, r#"{"mcpServers":[1,2]}"#).unwrap();
        let lines = install_desktop_with(&h, &FakeOpen::default());
        assert_eq!(
            std::fs::read_to_string(&h.desktop).unwrap(),
            r#"{"mcpServers":[1,2]}"#
        );
        assert!(
            lines.iter().any(|l| l.contains("could not be read")),
            "{lines:?}"
        );
    }

    #[test]
    fn the_first_backup_is_kept() {
        let h = home();
        let original = r#"{"theme":"dark","mcpServers":{"rustdm":{"command":"old"}}}"#;
        std::fs::write(&h.desktop, original).unwrap();
        install_desktop_with(&h, &FakeOpen::default());
        uninstall_desktop(&h.places);
        let backup = format!("{}{BACKUP_ENDING}", h.desktop.display());
        assert_eq!(std::fs::read_to_string(backup).unwrap(), original);
        let names: Vec<String> = std::fs::read_dir(h.desktop.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.len(), 2, "no temporary file left: {names:?}");
    }
}
