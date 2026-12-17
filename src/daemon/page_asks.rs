//! "Find files on this page" from the browser's panel (N6): the page waits
//! here until the dashboard takes it and shows the files it links to.

use super::core::DaemonCore;
use crate::ipc::protocol::{FindFilesParams, RpcError};

/// A page link longer than this is not one a person asked about.
const MAX_LINK_CHARS: usize = 4096;

impl DaemonCore {
    /// `ui.find_page`: keep `url` for the dashboard; a newer ask replaces an
    /// older one nobody has taken yet.
    pub fn ask_find_page(&self, params: FindFilesParams) -> Result<(), RpcError> {
        let url = params.url.trim();
        let parsed = url::Url::parse(url)
            .map_err(|e| RpcError::invalid_params(format!("Invalid URL: {e}")))?;
        if !matches!(parsed.scheme(), "http" | "https") || url.chars().count() > MAX_LINK_CHARS {
            return Err(RpcError::invalid_params(
                "Only http and https pages can be read",
            ));
        }
        if let Some(seen) = &params.seen {
            let links = crate::find::links::seen_links(&parsed, seen);
            self.seen_pages
                .lock()
                .unwrap()
                .remember(&parsed, links, std::time::Instant::now());
        }
        *self.page_ask.lock().unwrap() = Some(url.to_string());
        Ok(())
    }

    /// `ui.take_page`: the page waiting for the dashboard, once.
    pub fn take_page_ask(&self) -> Option<String> {
        self.page_ask.lock().unwrap().take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(url: &str) -> Result<(), RpcError> {
        DaemonCore::new().ask_find_page(FindFilesParams {
            url: url.to_string(),
            ai: false,
            seen: None,
        })
    }

    #[test]
    fn a_page_waits_once_and_a_newer_one_replaces_it() {
        let core = DaemonCore::new();
        let p = |url: &str| FindFilesParams {
            url: url.into(),
            ai: false,
            seen: None,
        };
        core.ask_find_page(p("https://a.example/one")).unwrap();
        core.ask_find_page(p("https://a.example/two")).unwrap();
        assert_eq!(
            core.take_page_ask().as_deref(),
            Some("https://a.example/two")
        );
        assert_eq!(core.take_page_ask(), None);
    }

    #[test]
    fn only_web_pages_are_kept() {
        assert!(ask("file:///C:/x").is_err());
        assert!(ask("not a link").is_err());
        assert!(ask(&format!("https://a.example/{}", "x".repeat(MAX_LINK_CHARS))).is_err());
        assert!(ask("https://a.example/post").is_ok());
    }
}
