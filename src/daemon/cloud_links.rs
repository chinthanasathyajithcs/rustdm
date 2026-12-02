//! Google Drive and Dropbox links in rdmd (spec MCP1b, section 5).

use super::link_check::{empty, file_found, unreachable};
use super::task::TaskRecord;
use super::DaemonCore;
use crate::cloud::folder::{
    read_page, Entry, FolderPage, ListingProblem, Names, EMPTY, TOO_BIG, UNREADABLE,
};
use crate::cloud::pages::{page_kind, page_message, CloudPage, PAGE_LIMIT};
use crate::cloud::{recognise, CloudHosts, CloudLink, FOLDER_HINT, GOOGLE_DOC_HINT, ONEDRIVE_HINT};
use crate::engine::Outcome;
use crate::error::Error;
use crate::ipc::protocol::{
    AddDownloadParams, AddedBy, FolderFile, FolderListing, LinkCheck, LinkKind, RpcError,
    CODE_INVALID_PARAMS,
};
use crate::probe::{probe, Probe};
use crate::template::{sanitize_component, with_zip_ending};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

/// The longest wait for a page that says why the file was not sent.
const PAGE_TIMEOUT: Duration = Duration::from_secs(20);
const OPEN_HINT: &str = "If it is a folder, paste the folder's own link.";
/// The answer Claude reads as "this link needs a sign-in".
const SIGN_IN_STATUS: u16 = 403;

impl DaemonCore {
    /// Reach the sites at `hosts` instead. For tests.
    pub fn with_cloud_hosts(mut self, hosts: CloudHosts) -> Self {
        self.cloud = hosts;
        self
    }

    /// An add of a share link as an add of the file it is about. One the
    /// browser sent is left alone: the browser already found the file.
    pub(super) fn cloud_add(
        &self,
        params: AddDownloadParams,
    ) -> Result<AddDownloadParams, RpcError> {
        if params.added_by == Some(AddedBy::Browser) {
            return Ok(params);
        }
        let Ok(url) = Url::parse(&params.url) else {
            return Ok(params);
        };
        let refused = match recognise(&url) {
            Some(CloudLink::DriveFolder { .. }) => Some(FOLDER_HINT),
            Some(CloudLink::GoogleDoc) => Some(GOOGLE_DOC_HINT),
            Some(CloudLink::OneDrive) => Some(ONEDRIVE_HINT),
            _ => None,
        };
        if let Some(hint) = refused {
            // The hint as it is: it is written for the user.
            return Err(RpcError::new(CODE_INVALID_PARAMS, hint, None));
        }
        Ok(match self.cloud.direct(&url) {
            Some((address, name)) => AddDownloadParams {
                url: address.to_string(),
                filename: params.filename.or(name),
                ..params
            },
            None => params,
        })
    }

    /// The engine's run ended with `outcome`. A web page in place of a Drive or
    /// Dropbox file is a failure with its reason: never the file, and never
    /// looked up as a video.
    pub(super) async fn cloud_page_to_error(
        &self,
        record: &Arc<Mutex<TaskRecord>>,
        outcome: Result<Outcome, Error>,
    ) -> Result<Outcome, Error> {
        if !matches!(outcome, Err(Error::WebPage)) {
            return outcome;
        }
        let address = {
            let rec = record.lock().unwrap();
            // One with cookies came from the browser, whatever an old queue says.
            let ours = rec.added_by != Some(AddedBy::Browser) && !rec.has_cookies;
            Url::parse(&rec.url)
                .ok()
                .filter(|url| ours && self.cloud.is_direct(url))
        };
        match address {
            Some(url) => Err(Error::CloudPage(page_message(self.cloud_page(&url).await))),
            None => outcome,
        }
    }

    /// Why `url` answers with a page: reads the start of it.
    async fn cloud_page(&self, url: &Url) -> CloudPage {
        let reading = async {
            let mut answer = self.client.get(url.clone()).send().await.ok()?;
            let (at, status) = (answer.url().clone(), answer.status().as_u16());
            let mut html = Vec::new();
            while html.len() < PAGE_LIMIT {
                match answer.chunk().await {
                    Ok(Some(chunk)) => html.extend_from_slice(&chunk),
                    _ => break,
                }
            }
            html.truncate(PAGE_LIMIT);
            let html = String::from_utf8_lossy(&html);
            Some(page_kind(&at, status, &html, &self.cloud))
        };
        match tokio::time::timeout(PAGE_TIMEOUT, reading).await {
            Ok(Some(page)) => page,
            _ => CloudPage::Other,
        }
    }

    /// `link.check` of a share link; none when `url` is not one.
    pub(super) async fn check_cloud_link(&self, url: &Url) -> Option<LinkCheck> {
        Some(match recognise(url)? {
            CloudLink::DriveFile { id, resource_key } => {
                let found = self.check_drive_file(&id, resource_key.as_deref()).await;
                // `open?id=` is also how Drive names a folder.
                match (url.path(), &found.hint) {
                    ("/open", Some(hint)) => LinkCheck {
                        hint: Some(format!("{hint} {OPEN_HINT}")),
                        ..found
                    },
                    _ => found,
                }
            }
            CloudLink::DropboxFile { .. } | CloudLink::DropboxFolder => {
                let (address, name) = self.cloud.direct(url)?;
                self.check_cloud_file(&address, name).await
            }
            CloudLink::DriveFolder { id, resource_key } => {
                match self.list_drive_folder(&id, resource_key.as_deref()).await {
                    Ok(listing) => LinkCheck {
                        name: Some(listing.name.clone()),
                        folder: Some(listing),
                        ..empty(LinkKind::Folder)
                    },
                    Err(problem) => not_listed(problem),
                }
            }
            CloudLink::GoogleDoc => hinted(LinkKind::Page, GOOGLE_DOC_HINT),
            CloudLink::OneDrive => hinted(LinkKind::Page, ONEDRIVE_HINT),
        })
    }

    /// Everything in a shared Drive folder, its subfolders included.
    pub(super) async fn list_drive_folder(
        &self,
        id: &str,
        key: Option<&str>,
    ) -> Result<FolderListing, ListingProblem> {
        let limit = self.cloud.limits.time;
        match tokio::time::timeout(limit, self.walk_folder(id, key)).await {
            Ok(listing) => listing,
            Err(_) => Err(ListingProblem::Unreachable(
                "Google took too long to list this folder".to_string(),
            )),
        }
    }

    async fn walk_folder(
        &self,
        id: &str,
        key: Option<&str>,
    ) -> Result<FolderListing, ListingProblem> {
        let limits = self.cloud.limits;
        let mut names = Names::default();
        let mut skipped = Skipped::default();
        let mut listing = FolderListing::default();
        let mut seen = HashSet::from([id.to_string()]);
        let mut waiting = VecDeque::from([Subfolder {
            id: id.to_string(),
            key: key.map(str::to_string),
            path: String::new(),
            level: 0,
        }]);
        while let Some(folder) = waiting.pop_front() {
            let top = folder.level == 0;
            let page = match self.folder_page(&folder.id, folder.key.as_deref()).await {
                Ok(page) => page,
                Err(problem) if top || problem == ListingProblem::TooBig => return Err(problem),
                Err(ListingProblem::SignIn | ListingProblem::Gone) => {
                    skipped.add(format!("{} (not shared)", folder.path));
                    continue;
                }
                Err(_) => {
                    let path = &folder.path;
                    listing.skipped.push(format!("{path} (couldn't be read)"));
                    continue;
                }
            };
            if top {
                // As one plain name: it goes into answers and becomes a folder.
                listing.name = Names::default().place("", &page.name);
            }
            for entry in page.entries {
                match entry {
                    Entry::Skipped { name } => skipped.add(under(&folder.path, &name)),
                    Entry::File { link, name } => {
                        if listing.files.len() >= limits.files {
                            return Err(ListingProblem::TooBig);
                        }
                        let path = names.place(&folder.path, &name);
                        listing.files.push(FolderFile { path, link });
                    }
                    Entry::Folder {
                        id,
                        resource_key,
                        name,
                    } => {
                        if !seen.insert(id.clone()) {
                            continue;
                        }
                        listing.folders += 1;
                        if listing.folders > limits.folders {
                            return Err(ListingProblem::TooBig);
                        }
                        waiting.push_back(Subfolder {
                            id,
                            key: resource_key,
                            path: names.place(&folder.path, &name),
                            level: folder.level + 1,
                        });
                    }
                }
            }
            if waiting.iter().any(|f| f.level > limits.levels) {
                return Err(ListingProblem::TooBig);
            }
        }
        listing.skipped = skipped.into_names();
        if listing.files.is_empty() && listing.skipped.is_empty() {
            return Err(ListingProblem::Empty);
        }
        Ok(listing)
    }

    /// One folder's page.
    async fn folder_page(&self, id: &str, key: Option<&str>) -> Result<FolderPage, ListingProblem> {
        let url = self.cloud.drive_folder(id, key);
        let failed = |e: reqwest::Error| ListingProblem::Unreachable(e.to_string());
        let mut answer = self.client.get(url).send().await.map_err(failed)?;
        if answer.url().host_str() == Some(self.cloud.sign_in.as_str()) {
            return Err(ListingProblem::SignIn);
        }
        match answer.status().as_u16() {
            401 | 403 => return Err(ListingProblem::SignIn),
            404 | 410 => return Err(ListingProblem::Gone),
            status if !answer.status().is_success() => {
                return Err(ListingProblem::Unreachable(format!(
                    "Google answered {status}"
                )))
            }
            _ => {}
        }
        let mut html = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(failed)? {
            html.extend_from_slice(&chunk);
            if html.len() > self.cloud.limits.page_bytes {
                return Err(ListingProblem::TooBig);
            }
        }
        read_page(&String::from_utf8_lossy(&html)).ok_or(ListingProblem::Unreadable)
    }

    /// Asked without passing Google's warning first, to know whether it has one.
    async fn check_drive_file(&self, id: &str, key: Option<&str>) -> LinkCheck {
        let plain = self.cloud.drive_file(id, key, false);
        match probe(&self.client, &plain).await {
            Ok(found) if found.is_unwanted_web_page() => match self.cloud_page(&plain).await {
                CloudPage::VirusWarning => {
                    let confirmed = self.cloud.drive_file(id, key, true);
                    LinkCheck {
                        unscanned: true,
                        ..self.check_cloud_file(&confirmed, None).await
                    }
                }
                page => page_found(page),
            },
            answer => self.describe(&plain, None, answer).await,
        }
    }

    async fn check_cloud_file(&self, address: &Url, name: Option<String>) -> LinkCheck {
        let answer = probe(&self.client, address).await;
        self.describe(address, name, answer).await
    }

    async fn describe(
        &self,
        address: &Url,
        name: Option<String>,
        answer: Result<Probe, Error>,
    ) -> LinkCheck {
        match answer {
            Ok(found) if found.is_unwanted_web_page() => page_found(self.cloud_page(address).await),
            Ok(found) => {
                let file = file_found(&found);
                LinkCheck {
                    name: name
                        .map(|name| with_zip_ending(&name, &found.final_url))
                        .or(file.name.clone()),
                    ..file
                }
            }
            Err(Error::LinkExpired { status: 404 | 410 }) => page_found(CloudPage::Gone),
            Err(Error::LinkExpired { status }) => LinkCheck {
                http_status: Some(status),
                ..unreachable(format!("The server answered {status}"))
            },
            Err(e) => unreachable(e.to_string()),
        }
    }
}

/// A folder still to be read.
struct Subfolder {
    id: String,
    key: Option<String>,
    path: String,
    /// 0 for the folder that was asked for.
    level: usize,
}

/// What a folder's answer leaves out, by name: not without end.
#[derive(Default)]
struct Skipped {
    names: Vec<String>,
    more: usize,
}

/// The most skipped names an answer carries.
const MAX_SKIPPED: usize = 500;

impl Skipped {
    fn add(&mut self, name: String) {
        if self.names.len() < MAX_SKIPPED {
            self.names.push(name);
        } else {
            self.more += 1;
        }
    }

    fn into_names(mut self) -> Vec<String> {
        if self.more > 0 {
            self.names.push(format!("… and {} more", self.more));
        }
        self.names
    }
}

/// `name` made safe, under `parent` ("" for the top). Nothing is saved there,
/// so it takes no name from a file.
fn under(parent: &str, name: &str) -> String {
    let name = sanitize_component(name);
    if parent.is_empty() {
        name
    } else {
        format!("{parent}/{name}")
    }
}

/// The answer about a folder that could not be listed.
fn not_listed(problem: ListingProblem) -> LinkCheck {
    match problem {
        ListingProblem::SignIn => page_found(CloudPage::SignIn),
        ListingProblem::Gone => page_found(CloudPage::Gone),
        ListingProblem::TooBig => hinted(LinkKind::Unreachable, TOO_BIG),
        ListingProblem::Unreadable => hinted(LinkKind::Unreachable, UNREADABLE),
        ListingProblem::Empty => hinted(LinkKind::Unreachable, EMPTY),
        ListingProblem::Unreachable(why) => unreachable(why),
    }
}

fn hinted(kind: LinkKind, hint: &str) -> LinkCheck {
    LinkCheck {
        hint: Some(hint.to_string()),
        ..empty(kind)
    }
}

/// The answer about a link that leads to `page`.
fn page_found(page: CloudPage) -> LinkCheck {
    let message = page_message(page);
    match page {
        // Claude has a hint of its own for a sign-in.
        CloudPage::SignIn => LinkCheck {
            http_status: Some(SIGN_IN_STATUS),
            ..unreachable(message.to_string())
        },
        CloudPage::Gone => LinkCheck {
            http_status: Some(404),
            ..hinted(LinkKind::Unreachable, message)
        },
        _ => hinted(LinkKind::Unreachable, message),
    }
}
