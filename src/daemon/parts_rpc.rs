//! `parts.*`: numbered parts on pages only the browser can open, opened as
//! tabs a few at a time (see `parts_tabs`), and the hook that sends a
//! download caught from one of those tabs to its list's folder.

use super::parts_tabs::{page_key, NewParts, PartCatch};
use super::{ai_rules, DaemonCore};
use crate::find::{parts, FoundFiles, HostPage};
use crate::ipc::protocol::{
    AddDownloadParams, AddedBy, FindFilesParams, NextPartsParams, PartsSummary, RpcError,
    StartPartsParams,
};
use std::time::Instant;
use url::Url;

impl DaemonCore {
    /// `parts.start`: a list of the pages for the browser that finding files
    /// on `page` gave (the last result, or found again), one set or all.
    pub async fn start_parts(&self, params: StartPartsParams) -> Result<PartsSummary, RpcError> {
        let page = Url::parse(params.page.trim())
            .map_err(|e| RpcError::invalid_params(format!("Invalid URL: {e}")))?;
        let kept = self
            .found_pages
            .lock()
            .unwrap()
            .recall(&page, Instant::now());
        let found = match kept {
            Some(found) => found,
            None => {
                self.find_page_files(FindFilesParams {
                    url: params.page.clone(),
                    ai: params.ai,
                    seen: None,
                })
                .await?
            }
        };
        let (name, pages) = pages_for_browser(&found, params.set.as_deref()).ok_or_else(|| {
            RpcError::invalid_params(match &params.set {
                Some(set) => format!("this page has no set {set} on pages for the browser"),
                None => "this page has no pages for the browser to open".to_string(),
            })
        })?;
        let base = self.get_defaults().folder;
        let folder_name = params.subfolder.as_deref().unwrap_or(&name);
        let folder = crate::mcp::batch::batch_folder(&base, Some(folder_name), |p| p.exists());
        let (added_by, ai_app) = if params.ai {
            let app = params.ai_app.as_deref().and_then(ai_rules::clean_app_name);
            (Some(AddedBy::Ai), app)
        } else {
            (Some(AddedBy::Browser), None)
        };
        Ok(self.parts_tabs.lock().unwrap().start(NewParts {
            name,
            folder,
            pages: pages.into_iter().map(|p| p.url).collect(),
            added_by,
            ai_app,
        }))
    }

    /// `parts.next`: the next pages of a list to open as tabs.
    pub fn next_parts(&self, params: NextPartsParams) -> Result<Vec<String>, RpcError> {
        self.parts_tabs
            .lock()
            .unwrap()
            .next(&params.id, params.want.min(10), Instant::now())
            .ok_or_else(|| RpcError::invalid_params("No such parts list"))
    }

    /// `parts.list`: every list, newest last.
    pub fn list_parts(&self) -> Vec<PartsSummary> {
        self.parts_tabs.lock().unwrap().summaries()
    }

    /// `parts.cancel`: forget a list; caught downloads go on.
    pub fn cancel_parts(&self, id: &str) -> bool {
        self.parts_tabs.lock().unwrap().cancel(id)
    }

    /// The list a download from the browser belongs to: the part page the
    /// extension names, else the page the browser says it came from.
    pub(super) fn parts_catch_for(&self, params: &AddDownloadParams) -> Option<PartCatch> {
        if params.added_by != Some(AddedBy::Browser) {
            return None;
        }
        let referer = params.context.as_ref().and_then(|c| c.referer.as_deref());
        let parts = self.parts_tabs.lock().unwrap();
        params
            .parts_page
            .as_deref()
            .into_iter()
            .chain(referer)
            .find_map(|page| parts.catch(page))
    }

    /// Note that a caught download came from its list's page.
    pub(super) fn parts_caught(&self, catch: &PartCatch, download_id: &str) {
        self.parts_tabs
            .lock()
            .unwrap()
            .caught(&catch.list, &catch.page, download_id);
    }
}

/// A download from a part page, sent to its list's folder: no "where to
/// save" box (the folder is chosen), shown to the AI app that asked for the
/// list, never refused as a file already downloaded.
pub(super) fn as_part(params: AddDownloadParams, catch: &PartCatch) -> AddDownloadParams {
    AddDownloadParams {
        destination: Some(catch.folder.clone()),
        added_by: catch.added_by,
        ai_app: catch.ai_app.clone(),
        again: true,
        parts_page: Some(page_key(&catch.page)),
        ..params
    }
}

/// The pages for the browser in `found`: the pieces of the set named `set`,
/// or with none named, every page (sets first, in part order). With the name
/// to give the list.
fn pages_for_browser(found: &FoundFiles, set: Option<&str>) -> Option<(String, Vec<HostPage>)> {
    let grouped = parts::group(found.host_pages.clone(), |p| p.name.as_str());
    let title = found.title.clone().unwrap_or_else(|| "Parts".to_string());
    let (name, pages) = match set {
        Some(wanted) => {
            let set = grouped
                .sets
                .into_iter()
                .find(|s| s.name.eq_ignore_ascii_case(wanted.trim()))?;
            (set.name, set.pieces.into_iter().map(|(_, p)| p).collect())
        }
        None => {
            let name = match grouped.sets.as_slice() {
                [only] if grouped.singles.is_empty() => only.name.clone(),
                _ => title,
            };
            let pages: Vec<HostPage> = grouped
                .sets
                .into_iter()
                .flat_map(|s| s.pieces.into_iter().map(|(_, p)| p))
                .chain(grouped.singles)
                .collect();
            (name, pages)
        }
    };
    (!pages.is_empty()).then_some((name, pages))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::Skipped;
    use crate::request_context::RequestContext;

    fn found_with(names: &[&str]) -> FoundFiles {
        FoundFiles {
            page: "https://paste.example/?a".to_string(),
            title: Some("Paste on paste.example".to_string()),
            sets: Vec::new(),
            files: Vec::new(),
            host_pages: names
                .iter()
                .enumerate()
                .map(|(n, name)| HostPage {
                    url: format!("https://h.example/f/{n}"),
                    name: name.to_string(),
                    link_text: String::new(),
                })
                .collect(),
            skipped: Skipped::default(),
            release: None,
            more_in_browser: false,
        }
    }

    #[test]
    fn the_pages_of_one_set_or_all_of_them() {
        let found = found_with(&["G.part02.rar", "G.part01.rar", "readme.txt"]);
        let (name, pages) = pages_for_browser(&found, Some("g.part*.rar")).unwrap();
        assert_eq!(name, "G.part*.rar");
        let urls: Vec<&str> = pages.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://h.example/f/1", "https://h.example/f/0"],
            "part order"
        );

        let (name, pages) = pages_for_browser(&found, None).unwrap();
        assert_eq!(name, "Paste on paste.example", "more than one set");
        assert_eq!(pages.len(), 3);

        let one_set = found_with(&["G.part01.rar", "G.part02.rar"]);
        assert_eq!(pages_for_browser(&one_set, None).unwrap().0, "G.part*.rar");
        assert!(pages_for_browser(&found, Some("other.part*.rar")).is_none());
        assert!(pages_for_browser(&found_with(&[]), None).is_none());
    }

    #[tokio::test]
    async fn a_download_from_a_part_page_goes_to_its_list() {
        let core = DaemonCore::new();
        let page = "https://paste.example/?a".to_string();
        core.found_pages.lock().unwrap().remember(
            &Url::parse(&page).unwrap(),
            found_with(&["G.part01.rar", "G.part02.rar"]),
            Instant::now(),
        );
        let list = core
            .start_parts(StartPartsParams {
                page,
                set: None,
                subfolder: None,
                ai: true,
                ai_app: Some("Claude".to_string()),
            })
            .await
            .unwrap();
        assert_eq!((list.name.as_str(), list.total), ("G.part*.rar", 2));
        assert!(list.folder.ends_with("G.part_.rar") || list.folder.ends_with("G.part*.rar"));
        let opened = core
            .next_parts(NextPartsParams {
                id: list.id.clone(),
                want: 3,
            })
            .unwrap();
        assert_eq!(opened.len(), 2);

        let from_browser = |referer: &str, parts_page: Option<&str>| AddDownloadParams {
            url: "https://cdn.example/G.part02.rar".to_string(),
            added_by: Some(AddedBy::Browser),
            context: Some(RequestContext {
                referer: Some(referer.to_string()),
                ..RequestContext::default()
            }),
            parts_page: parts_page.map(str::to_string),
            ..AddDownloadParams::default()
        };
        let catch = core
            .parts_catch_for(&from_browser("https://h.example/f/1", None))
            .expect("by the page it came from");
        assert_eq!(catch.folder, list.folder);
        let named = core
            .parts_catch_for(&from_browser(
                "https://elsewhere.example/",
                Some("https://h.example/f/0"),
            ))
            .expect("by the tab the extension names");
        assert_eq!(named.page, "https://h.example/f/0");
        assert!(core
            .parts_catch_for(&from_browser("https://elsewhere.example/", None))
            .is_none());

        let part = as_part(from_browser("https://h.example/f/1", None), &catch);
        assert_eq!(part.destination.as_deref(), Some(list.folder.as_path()));
        assert_eq!(part.added_by, Some(AddedBy::Ai));
        assert_eq!(part.ai_app.as_deref(), Some("Claude"));
        assert!(part.again);
    }
}
