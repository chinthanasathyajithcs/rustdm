//! Ready-made requests the user can pick from the AI app's menu (N1d): each
//! fills in a message that asks the AI to use rustdm's tools for a common job.

use super::tools::RustdmServer;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{PromptMessage, Role};
use rmcp::schemars::{self, JsonSchema};
use rmcp::{prompt, prompt_router};
use serde::Deserialize;

const NIGHT: &str = "02:00";
const SLOW_LIMIT: &str = "1 MB/s";
const SLOW_MINUTES: &str = "60";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PageArgs {
    /// The download page's link.
    pub page: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LaterArgs {
    /// The links to download, separated by spaces or new lines.
    pub links: String,
    /// When to start, such as 23:30 or "in 2 hours" (02:00 if left out).
    #[serde(default)]
    pub time: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SlowArgs {
    /// The cap for all downloads together, such as "500 KB/s" (1 MB/s if left out).
    #[serde(default)]
    pub limit: Option<String>,
    /// For how many minutes (60 if left out).
    #[serde(default)]
    pub minutes: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FinishedArgs {
    /// The download's id, such as dl_3 (the newest finished one if left out).
    #[serde(default)]
    pub id: Option<String>,
}

fn ask(text: String) -> Vec<PromptMessage> {
    vec![PromptMessage::new_text(Role::User, text)]
}

/// What the user typed, or the default when they left it empty.
fn or<'a>(given: &'a Option<String>, default: &'a str) -> &'a str {
    given
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
}

#[prompt_router(vis = "pub(super)")]
impl RustdmServer {
    /// Find the files on a download page and download the ones you pick.
    #[prompt(name = "download_from_page")]
    async fn download_from_page(&self, Parameters(a): Parameters<PageArgs>) -> Vec<PromptMessage> {
        ask(format!(
            "Use rustdm's find_files on {}. Show me the files with their sizes, which ones rustdm suggests and why, and any missing parts. Then download only the ones I pick, into one folder named after the page.",
            a.page.trim()
        ))
    }

    /// How your downloads are going.
    #[prompt(name = "my_downloads")]
    async fn my_downloads(&self) -> Vec<PromptMessage> {
        ask("Show me how my rustdm downloads are going with the status tool: what is running, what is done and where it was saved, what waits for me, and anything that failed with what I can do about it.".to_string())
    }

    /// Download links later, such as tonight.
    #[prompt(name = "download_later")]
    async fn download_later(&self, Parameters(a): Parameters<LaterArgs>) -> Vec<PromptMessage> {
        ask(format!(
            "Download these links with rustdm, starting at {} (use the download tool's start_at), and tell me the sizes and whether my drive has room:\n{}",
            or(&a.time, NIGHT),
            a.links.trim()
        ))
    }

    /// Slow all downloads down for a while.
    #[prompt(name = "slow_down")]
    async fn slow_down(&self, Parameters(a): Parameters<SlowArgs>) -> Vec<PromptMessage> {
        ask(format!(
            "Cap all rustdm downloads together at {} for {} minutes with the speed tool (all), and tell me when the cap ends.",
            or(&a.limit, SLOW_LIMIT),
            or(&a.minutes, SLOW_MINUTES)
        ))
    }

    /// Unpack a finished download and scan it for viruses.
    #[prompt(name = "unpack_and_scan")]
    async fn unpack_and_scan(&self, Parameters(a): Parameters<FinishedArgs>) -> Vec<PromptMessage> {
        let which = match a.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => format!("rustdm download {id}"),
            None => "my newest finished rustdm download".to_string(),
        };
        ask(format!(
            "Unpack {which} if it is an archive, then scan it for viruses. Wait for both and tell me where the files are and what the scan found."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_prompt_is_listed_with_its_arguments() {
        let prompts = RustdmServer::prompt_router().list_all();
        let names: Vec<&str> = prompts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names.len(), 5, "{names:?}");
        let page = prompts
            .iter()
            .find(|p| p.name == "download_from_page")
            .unwrap();
        let args = page.arguments.clone().unwrap_or_default();
        assert_eq!(args.len(), 1);
        assert_eq!(args[0].name, "page");
        assert_eq!(args[0].required, Some(true));
        let later = prompts.iter().find(|p| p.name == "download_later").unwrap();
        let time = later
            .arguments
            .clone()
            .unwrap()
            .into_iter()
            .find(|a| a.name == "time");
        assert_ne!(time.unwrap().required, Some(true));
    }

    #[test]
    fn empty_answers_take_the_default() {
        assert_eq!(or(&None, NIGHT), "02:00");
        assert_eq!(or(&Some(" ".into()), NIGHT), "02:00");
        assert_eq!(or(&Some("23:30".into()), NIGHT), "23:30");
    }
}
