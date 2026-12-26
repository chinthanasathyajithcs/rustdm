//! The actions Claude can call (spec MCP1, section 5.3). None opens, runs or
//! reads a downloaded file.

use super::answers::{check_text, failure_text, status_line, users_line, users_view, view};
use super::fence::{is_ai, newest, users_unfinished};
use super::link::{DaemonLink, McpFailure};
use crate::ipc::protocol::{DownloadDefaults, DownloadSummary, LinkCheck};
use rmcp::handler::server::router::prompt::PromptRouter;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::RequestMetaObject;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::schemars::{self, JsonSchema};
use rmcp::{prompt_handler, tool, tool_handler, tool_router, Peer, RoleServer, ServerHandler};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// What the AI app is told when it connects. Some apps show only this and the
/// tools' names until the AI looks one up, so when to use rustdm comes first.
const INSTRUCTIONS: &str = "\
Use rustdm whenever the user wants to get something onto this computer: a file, a program or its setup, a video, music, documents, every file on a page. They may not say \"download\" or \"rustdm\": \"get me VLC\", \"I need the OBS setup\", \"save these\", \"the trailer, please\", \"where can I get X\". It is the user's own download manager, so go to it first: not curl, wget, a script, a package manager the user didn't ask for, or a link you remember.

How: a link to a file or video -> download. A download page or a GitHub project -> find_files, which gives the real, current links; download the one the user asked for, or show them and ask. Only a name -> find_files on its official download page (look that page up with web search if you have it, else use the project's well-known site). Not sure what a link is -> check_link. A file link from a search result may be old: find_files on the site's own page gives the current one. \"Is it done?\" -> status. Later or slower -> start_at, schedule, speed. Parts find_files lists for the browser -> open_in_browser.

Never make up a link, a version, a size or that a download finished: take them from rustdm's answers. For a video, ask which quality unless the user said. Say so when something is big. If rustdm can't reach a file or waits for the user, tell them what it said and ask for a direct link; don't quietly download it another way.

Not for a project's packages (npm, pip, cargo), git clones, or only reading a page.";

/// Above the user's own downloads in `list`.
const USERS_OWN: &str =
    "The user's own downloads (you can only change their speed, and only when the user asks):";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LinkParam {
    /// The link to check.
    pub link: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct IdsParam {
    /// Download ids such as "dl_3". Left out: all of your downloads.
    #[serde(default)]
    pub ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdList {
    /// Download ids such as ["dl_3", "dl_4"].
    pub ids: Vec<String>,
}

/// Opens the dashboard for the user (spec MCP1: show Claude's downloads).
pub type Opener = Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>;

/// Not again within this long: a dashboard just opened takes a moment to connect.
const REOPEN_AFTER: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Clone)]
pub struct RustdmServer {
    pub(super) link: Arc<DaemonLink>,
    opener: Opener,
    last_opened: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// The connected app's name from the MCP handshake, once a call has read it.
    app: Arc<std::sync::OnceLock<Option<String>>>,
    tool_router: ToolRouter<Self>,
    prompt_router: PromptRouter<Self>,
}

/// A text line for Claude plus the same facts as fields.
pub(super) fn answer(text: String, data: Value) -> CallToolResult {
    let message = text.clone();
    answer_with(text, message, data)
}

/// `answer`, for a text that repeats a long list of the fields: `message` is
/// only what the fields don't say. Some apps (Claude Code) give the AI the
/// fields and not the text, so what to do next has to be in both.
pub(super) fn answer_with(text: String, message: String, mut data: Value) -> CallToolResult {
    if let Some(fields) = data.as_object_mut() {
        fields.insert("message".to_string(), Value::String(message));
    }
    let mut result = CallToolResult::structured(data);
    result.content = vec![ContentBlock::text(text)];
    result
}

pub(super) fn failed(failure: &McpFailure) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(failure_text(failure))])
}

impl RustdmServer {
    /// Every action rustdm offers, as an MCP client lists them.
    pub fn tool_list() -> Vec<rmcp::model::Tool> {
        Self::tool_router().list_all()
    }

    /// Note the connected app's name from the handshake (the same for the whole
    /// connection). Every tool that acts calls it: a new connection may only
    /// pause or allow downloads an earlier one added.
    pub(super) fn learn_app(&self, peer: &Peer<RoleServer>) {
        self.app
            .get_or_init(|| peer.peer_info().map(|info| info.client_info.name.clone()));
    }

    /// The connected app's name, as it gave it; rdmd cleans it.
    pub(super) fn app_name(&self) -> Option<String> {
        self.app.get().cloned().flatten()
    }

    /// Open the dashboard so the user sees Claude's downloads: when the setting
    /// is on, none is open, and none was opened a moment ago.
    pub(super) async fn show_downloads(&self) {
        let defaults: Result<crate::ipc::protocol::DownloadDefaults, _> =
            self.link.call("daemon.get_defaults", None).await;
        let ping: Result<crate::ipc::protocol::PingResult, _> =
            self.link.call("daemon.ping", None).await;
        let (Ok(defaults), Ok(ping)) = (defaults, ping) else {
            return;
        };
        if !defaults.show_claude_downloads || ping.dashboards > 0 {
            return;
        }
        {
            let mut last = self.last_opened.lock().unwrap();
            if last.is_some_and(|at| at.elapsed() < REOPEN_AFTER) {
                return;
            }
            *last = Some(std::time::Instant::now());
        }
        if let Err(e) = (self.opener)() {
            tracing::warn!("could not open the dashboard: {e}");
        }
    }

    /// An AI download by id; any other download is "not found".
    pub(super) async fn ai_download(&self, id: &str) -> Result<DownloadSummary, McpFailure> {
        let found: DownloadSummary = self
            .link
            .call("download.status", Some(json!({ "id": id })))
            .await?;
        if is_ai(&found) {
            Ok(found)
        } else {
            Err(McpFailure::NotFound)
        }
    }

    /// A download whose speed the AI may change: its own, or an unfinished one
    /// of the user's while the setting is on. Any other is "not found".
    pub(super) async fn slowable_download(&self, id: &str) -> Result<DownloadSummary, McpFailure> {
        let found: DownloadSummary = self
            .link
            .call("download.status", Some(json!({ "id": id })))
            .await?;
        if is_ai(&found) || (users_unfinished(&found) && self.may_slow_any().await?) {
            Ok(found)
        } else {
            Err(McpFailure::NotFound)
        }
    }

    async fn may_slow_any(&self) -> Result<bool, McpFailure> {
        let defaults: DownloadDefaults = self.link.call("daemon.get_defaults", None).await?;
        Ok(defaults.ai_slows_any_download)
    }

    /// The AI's downloads, and the user's unfinished ones it may slow down.
    async fn listed(&self) -> Result<(Vec<DownloadSummary>, Vec<DownloadSummary>), McpFailure> {
        let all: Vec<DownloadSummary> = self.link.call("download.list", None).await?;
        let users = match self.may_slow_any().await? {
            true => newest(&all, users_unfinished),
            false => Vec::new(),
        };
        Ok((newest(&all, is_ai), users))
    }

    /// Lines and fields for each id: the download, or why it has none.
    pub(super) async fn each_id<F, Fut>(&self, ids: &[String], act: F) -> CallToolResult
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = Result<DownloadSummary, McpFailure>>,
    {
        let mut lines = Vec::new();
        let mut fields = Vec::new();
        for id in ids {
            match act(id.clone()).await {
                Ok(d) if is_ai(&d) => {
                    lines.push(status_line(&d));
                    fields.push(json!(view(&d)));
                }
                Ok(d) => {
                    lines.push(users_line(&d));
                    fields.push(json!(users_view(&d)));
                }
                Err(McpFailure::Updated) => return failed(&McpFailure::Updated),
                Err(f) => {
                    let why = failure_text(&f);
                    lines.push(format!("{id}: {why}"));
                    fields.push(json!({ "id": id, "error": why }));
                }
            }
        }
        answer(lines.join("\n"), json!({ "downloads": fields }))
    }
}

#[tool_router]
impl RustdmServer {
    /// A server that opens no dashboard; `with_opener` gives it one.
    pub fn new(link: DaemonLink) -> Self {
        Self {
            link: Arc::new(link),
            opener: Arc::new(|| Ok(())),
            last_opened: Arc::default(),
            app: Arc::default(),
            tool_router: Self::tool_router(),
            prompt_router: Self::prompt_router(),
        }
    }

    pub fn with_opener(mut self, opener: Opener) -> Self {
        self.opener = opener;
        self
    }

    #[tool(
        description = "Say what a link is without downloading it. Use this when you are not sure what a link leads to: a file (name, size, whether it can resume), a video (title, length and its qualities with sizes), a shared Google Drive folder (its files and subfolders), a web page, or out of reach.",
        annotations(read_only_hint = true)
    )]
    async fn check_link(&self, Parameters(p): Parameters<LinkParam>) -> CallToolResult {
        let found: Result<LinkCheck, McpFailure> = self
            .link
            .call("link.check", Some(json!({ "url": p.link, "ai": true })))
            .await;
        match found {
            Ok(check) => answer(check_text(&check), json!(check)),
            Err(f) => failed(&f),
        }
    }

    #[tool(
        description = "Find the real download links. Use this when the user names a program or gives a page instead of a file's link, and before telling them where to get something. Reads a download page (a game, software or release page) and lists the files it links to, without downloading: names, sizes, numbered parts grouped into sets with any missing part named, the same file on other servers, and file-host pages the user must open in the browser. Links that open a page with the real download link on it (a \"Download\" button page, a mirror page) are opened one step deeper, and each file found there says which page it was on. A PrivateBin paste link (the key after its #, as shared) is opened as the browser would and its links are listed. Ads, link shorteners and ordinary pages are left out and counted. For the newest version of a program on GitHub, give its project link (https://github.com/owner/name): you get the newest release's files with the SHA-256 the project publishes. Show the user the list and download only what they pick.",
        annotations(read_only_hint = true)
    )]
    async fn find_files(
        &self,
        Parameters(p): Parameters<super::page::PageParam>,
    ) -> CallToolResult {
        self.find_on_page(&p.page).await
    }

    #[tool(
        description = "Open the pages find_files listed for the browser (numbered parts on a file host with a download button or a browser check) in the user's own browser as tabs, a few at a time, after the user agreed to download them. The user presses the rustdm button in Chrome or Edge, chooses Open the parts, then presses each site's download button; rustdm catches every part into one folder, closes its tab and opens the next. Give the same `page` as find_files and the `set` name it showed. Nothing is clicked for the user."
    )]
    async fn open_in_browser(
        &self,
        Parameters(p): Parameters<super::parts::OpenPartsParam>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.open_parts(p).await
    }

    #[tool(
        description = "Download files, programs or videos to the user's computer. Use this, not curl or wget, whenever the user wants something downloaded or saved. Takes one or more links (up to 100): real ones from the user, find_files or a page, never from memory. One link goes to the user's download folder; several go into one new folder named by `subfolder` (use the page or shared folder's title). A video link without `quality` is not downloaded: you get its qualities with sizes to ask the user from. A `folder` outside the download folder, or a link on the user's own network, waits for the user's OK. Each line says what happened and the size. A shared Google Drive folder goes alone, as the only link: up to 20 files start, more than that adds nothing and you ask the user. Never set `all` unless the user said to download everything; use `files` for only some."
    )]
    async fn download(
        &self,
        Parameters(p): Parameters<super::download::DownloadParams>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.download_links(p).await
    }

    #[tool(
        description = "Wait until the given downloads finish, fail, or wait for the user (at most `max_seconds`: 300 by default, 600 at most), sending progress meanwhile. If time runs out it says what is still running; call it again to keep watching.",
        annotations(read_only_hint = true)
    )]
    async fn wait(
        &self,
        Parameters(p): Parameters<super::control::WaitParams>,
        meta: RequestMetaObject,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.wait_for(p, meta.get_progress_token(), peer).await
    }

    #[tool(description = "Pause your downloads; they keep what they have.")]
    async fn pause(
        &self,
        Parameters(p): Parameters<IdList>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.act_on(&p.ids, "download.pause").await
    }

    #[tool(description = "Resume your paused or failed downloads.")]
    async fn resume(
        &self,
        Parameters(p): Parameters<IdList>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.act_on(&p.ids, "download.resume").await
    }

    #[tool(
        description = "Cancel your downloads and delete their unfinished parts. A finished file is never touched.",
        annotations(destructive_hint = true)
    )]
    async fn cancel(
        &self,
        Parameters(p): Parameters<IdList>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.act_on(&p.ids, "download.cancel").await
    }

    #[tool(
        description = "Start a download that is waiting for the user's OK. Call it only after the user has agreed in this chat; the user's client asks them to confirm. The user may have asked to approve every AI download."
    )]
    async fn allow_download(
        &self,
        Parameters(p): Parameters<super::control::IdParam>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.allow(&p.id).await
    }

    #[tool(
        description = "Give a download a new link when its old one expired, and continue it from where it stopped. Works for the user's downloads too when the user gives you the id. The new link must be the same file."
    )]
    async fn refresh_link(
        &self,
        Parameters(p): Parameters<super::refresh::RefreshParams>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.refresh(p).await
    }

    #[tool(
        description = "Unpack your download into a new folder beside it, named after the archive. Call it right away, also when the download is still running: rustdm then unpacks it by itself once it is finished, even if this app is closed. .zip works always; .7z, .rar and sets of parts (.part1.rar, .7z.001) need 7-Zip on the user's computer. For a set, give any part's id: rustdm waits for every part. The archive is kept and nothing is overwritten. If it needs a password, ask the user for it. It runs in the background: call wait to know when it is done."
    )]
    async fn unpack(
        &self,
        Parameters(p): Parameters<super::after::UnpackParam>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.start_after(&p.id, "download.unpack", p.password).await
    }

    #[tool(
        description = "Scan your finished download for viruses with the scanner the computer already has (Microsoft Defender on Windows, ClamAV elsewhere), and the folder it was unpacked into, if it was. Only reports: nothing is moved or deleted. It runs in the background: call wait to know the result, and tell the user if anything is found.",
        annotations(read_only_hint = true)
    )]
    async fn scan(
        &self,
        Parameters(p): Parameters<super::control::IdParam>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.start_after(&p.id, "download.scan", None).await
    }

    #[tool(
        description = "Set when your downloads start or pause by themselves, in the user's local time, such as starting at night and pausing in the morning. The times given replace earlier ones: leave both out to clear them. A running download given a later start stops and waits; a paused one starts at the time."
    )]
    async fn schedule(
        &self,
        Parameters(p): Parameters<super::timing::ScheduleToolParams>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.set_times(p).await
    }

    #[tool(
        description = "Cap the speed of downloads, or of every rustdm download together with `all` (only when the user asks to slow rustdm down), so the internet stays usable. Works for the user's own running and queued downloads too (list gives their ids), but only when the user asks, such as \"slow the game down until my file is here\": cap that one, and remove the cap afterwards (a cap the user had set comes back then). With `for_minutes` the cap ends by itself and the cap from before comes back."
    )]
    async fn speed(
        &self,
        Parameters(p): Parameters<super::timing::SpeedParams>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.set_speed(p).await
    }

    #[tool(
        description = "Move your queued downloads to the front of the queue, in the order given, so they start next. Running downloads keep running."
    )]
    async fn move_first(
        &self,
        Parameters(p): Parameters<IdList>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        self.learn_app(&peer);
        self.move_to_front(&p.ids).await
    }

    #[tool(
        description = "Progress of your downloads; use this when the user asks how a download is going or whether it finished: state, percent, size, speed, time left, where the file is, and any error. Give ids, or leave them out for all of them.",
        annotations(read_only_hint = true)
    )]
    async fn status(&self, Parameters(p): Parameters<IdsParam>) -> CallToolResult {
        match p.ids {
            Some(ids) => {
                self.each_id(&ids, |id| async move { self.ai_download(&id).await })
                    .await
            }
            None => self.list_answer().await,
        }
    }

    #[tool(
        description = "Your downloads (the ones you added), newest first, at most 50, then the user's own running and queued downloads, whose speed is all you can change.",
        annotations(read_only_hint = true)
    )]
    async fn list(&self) -> CallToolResult {
        self.list_answer().await
    }
}

impl RustdmServer {
    async fn list_answer(&self) -> CallToolResult {
        let (mine, users) = match self.listed().await {
            Ok(both) => both,
            Err(f) => return failed(&f),
        };
        let mut lines: Vec<String> = mine.iter().map(status_line).collect();
        lines.extend(self.parts_lines().await);
        if lines.is_empty() {
            lines.push("You have not added any downloads yet.".to_string());
        }
        if !users.is_empty() {
            lines.push(USERS_OWN.to_string());
            lines.extend(users.iter().map(users_line));
        }
        answer(
            lines.join("\n"),
            json!({
                "downloads": mine.iter().map(view).collect::<Vec<_>>(),
                "users_downloads": users.iter().map(users_view).collect::<Vec<_>>(),
            }),
        )
    }
}

#[tool_handler(router = self.tool_router)]
#[prompt_handler(router = self.prompt_router)]
impl ServerHandler for RustdmServer {
    fn get_info(&self) -> ServerConfig {
        let can = ServerCapabilities::builder()
            .enable_tools()
            .enable_prompts();
        ServerConfig::new(can.build())
            .with_server_info({
                let mut me = Implementation::new("rustdm", crate::VERSION);
                me.title = Some("rustdm".to_string());
                me.description = Some("Fast, resumable downloads with rustdm".to_string());
                me.icons = Some(super::icon::icons());
                me.website_url =
                    Some("https://github.com/chinthanasathyajithcs/rustdm".to_string());
                me
            })
            .with_instructions(INSTRUCTIONS)
    }
}

#[cfg(test)]
mod tests {
    use super::{RustdmServer, INSTRUCTIONS};

    /// Claude Code cuts a server's instructions when they are long.
    const MOST_CHARS: usize = 2000;

    #[test]
    fn the_instructions_say_when_to_use_rustdm_first_and_fit() {
        assert!(INSTRUCTIONS.starts_with("Use rustdm whenever"));
        assert!(INSTRUCTIONS.chars().count() <= MOST_CHARS);
        assert!(!INSTRUCTIONS.contains("  "), "a line break went missing");
    }

    #[test]
    fn the_instructions_name_only_tools_there_are() {
        let tools = RustdmServer::tool_list();
        for (_, after) in INSTRUCTIONS
            .match_indices("-> ")
            .map(|(at, arrow)| INSTRUCTIONS.split_at(at + arrow.len()))
        {
            let end = after
                .find(|c: char| !(c.is_ascii_lowercase() || c == '_'))
                .unwrap_or(after.len());
            let name = &after[..end];
            // `start_at` is a setting of `download`.
            if name != "start_at" {
                assert!(tools.iter().any(|t| t.name == name), "no tool {name}");
            }
        }
    }

    #[test]
    fn allow_download_says_the_user_may_approve_every_ai_download() {
        let allow = RustdmServer::tool_list()
            .into_iter()
            .find(|t| t.name == "allow_download")
            .unwrap();
        let text = allow.description.unwrap_or_default();
        assert!(text.contains("approve every AI download"), "{text}");
    }
}
