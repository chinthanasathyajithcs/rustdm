//! The `download` action for a shared Google Drive folder (spec MCP1b,
//! section 6): which files, where they go, and what came of them.

use super::answers::{
    already_have_line, at_most, check_text, count_text, failure_text, folder_size_text,
    folder_text, size_text, skipped_line, wait_text, WAITING_HINT,
};
use super::batch::{batch_folder, folder_name};
use super::download::DownloadParams;
use super::link::{DaemonLink, McpFailure};
use super::tools::{answer, failed, RustdmServer};
use crate::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadStatus, DownloadSummary, FolderFile, FolderListing,
    LinkCheck, LinkKind,
};
use rmcp::model::CallToolResult;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinSet;

/// A folder with more files than this is not downloaded before the user says so.
pub const ASK_ABOVE: usize = 20;

/// How many files are asked about at once, and for how long in all.
const CHECKS_AT_ONCE: usize = 8;
const CHECKS_TIME: Duration = Duration::from_secs(90);

/// What a call asks of a folder.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick<'a> {
    All(Vec<&'a FolderFile>),
    /// Too many to start without asking.
    Ask,
    /// Files that are not there, or not told apart.
    Wrong(String),
}

/// Which files of `listing` to download: the named ones, or every one when
/// there are few or the user said all.
pub fn pick_files<'a>(listing: &'a FolderListing, files: Option<&[String]>, all: bool) -> Pick<'a> {
    let Some(asked) = files else {
        return if all || listing.files.len() <= ASK_ABOVE {
            Pick::All(listing.files.iter().collect())
        } else {
            Pick::Ask
        };
    };
    let mut found: Vec<&FolderFile> = Vec::new();
    let (mut missing, mut unclear) = (Vec::new(), Vec::new());
    for name in asked {
        match matching(listing, &name.trim().replace('\\', "/")).as_slice() {
            [] => missing.push(name.as_str()),
            [file] if found.contains(file) => {}
            [file] => found.push(file),
            _ => unclear.push(name.as_str()),
        }
    }
    let mut why = Vec::new();
    if asked.is_empty() {
        why.push("No files were named.".to_string());
    }
    if !missing.is_empty() {
        why.push(format!("Not in this folder: {}.", missing.join(", ")));
    }
    if !unclear.is_empty() {
        let names = unclear.join(", ");
        why.push(format!(
            "In more than one subfolder, so give the path: {names}."
        ));
    }
    if why.is_empty() {
        Pick::All(found)
    } else {
        Pick::Wrong(why.join(" "))
    }
}

/// The files `name` means: by path, by name alone, then the same in any case.
fn matching<'a>(listing: &'a FolderListing, name: &str) -> Vec<&'a FolderFile> {
    let lower = name.to_lowercase();
    let tries: [&dyn Fn(&str) -> bool; 4] = [
        &|path| path == name,
        &|path| last_part(path) == name,
        &|path| path.to_lowercase() == lower,
        &|path| last_part(path).to_lowercase() == lower,
    ];
    tries
        .iter()
        .map(|fits| {
            let files = listing.files.iter();
            files.filter(|f| fits(&f.path)).collect::<Vec<_>>()
        })
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}

fn last_part(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What came of one file.
enum Added {
    Yes {
        download: Box<DownloadSummary>,
        size: Option<u64>,
        unscanned: bool,
    },
    No(String),
    /// The user has it already: the line to say so.
    Have(String),
}

type Checks = Vec<Option<Result<LinkCheck, McpFailure>>>;

impl RustdmServer {
    /// Download a shared folder, or say what is needed first.
    pub(super) async fn download_folder(
        &self,
        link: &str,
        listing: FolderListing,
        p: &DownloadParams,
        base: PathBuf,
    ) -> CallToolResult {
        let files = match pick_files(&listing, p.files.as_deref(), p.all) {
            Pick::All(files) => files,
            Pick::Ask => return ask(&listing),
            Pick::Wrong(why) => {
                let text = format!("Nothing was added. {why}\n{}", folder_text(&listing));
                return answer(text, json!({ "folder": listing, "results": [] }));
            }
        };
        let name = folder_name(Some(p.subfolder.as_deref().unwrap_or(&listing.name)));
        // As for plain links: a folder Claude named is not looked at.
        let folder = if p.folder.is_none() {
            batch_folder(&base, Some(&name), |path| path.exists())
        } else {
            base.join(name)
        };
        let checks = check_all(&self.link, &files).await;
        let request = super::download::request_id();
        let mut results = Vec::new();
        for (file, check) in files.iter().zip(checks) {
            match self.add_file(file, check, &folder, p.again, &request).await {
                Ok(added) => results.push((*file, added)),
                Err(failure) => return failed(&failure),
            }
        }
        if results.iter().any(|(_, a)| matches!(a, Added::Yes { .. })) {
            self.show_downloads().await;
        }
        let text = folder_answer(&listing, &folder, &results);
        let data: Vec<Value> = results.iter().map(|(f, a)| fields(f, a)).collect();
        answer(
            text,
            json!({ "link": link, "folder": folder, "results": data, "skipped": listing.skipped }),
        )
    }

    /// Add one file. An error ends the whole call.
    async fn add_file(
        &self,
        file: &FolderFile,
        check: Option<Result<LinkCheck, McpFailure>>,
        folder: &Path,
        again: bool,
        request: &str,
    ) -> Result<Added, McpFailure> {
        let check = match check {
            // Not reached in time: added all the same, its size not known yet.
            None => None,
            Some(Ok(check)) if check.kind == LinkKind::File => Some(check),
            Some(Ok(check)) => return Ok(Added::No(check_text(&check))),
            Some(Err(failure)) => return not_added(failure),
        };
        let mut parts: Vec<&str> = file.path.split('/').collect();
        let name = parts.pop().unwrap_or_default().to_string();
        let params = AddDownloadParams {
            url: file.link.clone(),
            destination: Some(parts.iter().fold(folder.to_path_buf(), |at, p| at.join(p))),
            filename: Some(name),
            connections: None,
            max_bytes_per_sec: None,
            context: None,
            quality: None,
            added_by: Some(AddedBy::Ai),
            choice_id: None,
            page: None,
            ai_app: self.app_name(),
            again,
            request: Some(request.to_string()),
            size_hint: check.as_ref().and_then(|c| c.size_bytes),
            ..Default::default()
        };
        let added: Result<DownloadSummary, McpFailure> =
            self.link.call("download.add", Some(json!(params))).await;
        match added {
            Ok(download) => Ok(Added::Yes {
                size: download
                    .total_bytes
                    .or(check.as_ref().and_then(|c| c.size_bytes)),
                unscanned: check.is_some_and(|c| c.unscanned),
                download: Box::new(download),
            }),
            Err(failure) => not_added(failure),
        }
    }
}

/// Trouble with one file, unless it is trouble with rdmd itself.
fn not_added(failure: McpFailure) -> Result<Added, McpFailure> {
    match failure {
        McpFailure::Updated | McpFailure::NotStarted(_) => Err(failure),
        McpFailure::AlreadyHave(found) => Ok(Added::Have(already_have_line(&found))),
        other => Ok(Added::No(failure_text(&other))),
    }
}

/// Ask about every file, several at once, each on a connection of its own.
/// One not reached in time has no answer.
async fn check_all(link: &DaemonLink, files: &[&FolderFile]) -> Checks {
    let waiting: VecDeque<(usize, String)> = files
        .iter()
        .enumerate()
        .map(|(n, file)| (n, file.link.clone()))
        .collect();
    let waiting = Arc::new(Mutex::new(waiting));
    let answers: Arc<Mutex<Checks>> = Arc::new(Mutex::new(vec![None; files.len()]));
    let mut workers = JoinSet::new();
    for _ in 0..CHECKS_AT_ONCE.min(files.len()) {
        let (link, waiting, answers) = (link.another(), Arc::clone(&waiting), Arc::clone(&answers));
        workers.spawn(async move {
            loop {
                let next = waiting.lock().unwrap().pop_front();
                let Some((n, url)) = next else { return };
                let check = link
                    .call("link.check", Some(json!({ "url": url, "ai": true })))
                    .await;
                answers.lock().unwrap()[n] = Some(check);
            }
        });
    }
    let all = async { while workers.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(CHECKS_TIME, all).await;
    workers.abort_all();
    let answers = answers.lock().unwrap();
    answers.clone()
}

fn ask(listing: &FolderListing) -> CallToolResult {
    let text = format!(
        "{} has {}, so nothing was added yet. Ask the user: all of them, or only some? Then call download again with all set to true, or with files.\n{}",
        listing.name,
        folder_size_text(listing),
        folder_text(listing)
    );
    answer(text, json!({ "folder": listing, "results": [] }))
}

fn folder_answer(
    listing: &FolderListing,
    folder: &Path,
    results: &[(&FolderFile, Added)],
) -> String {
    let added: Vec<(&FolderFile, &DownloadSummary, Option<u64>, bool)> = results
        .iter()
        .filter_map(|(file, added)| match added {
            Added::Yes {
                download,
                size,
                unscanned,
            } => Some((*file, download.as_ref(), *size, *unscanned)),
            Added::No(_) | Added::Have(_) => None,
        })
        .collect();
    let mut lines = vec![summary_line(listing, folder, results.len(), &added)];
    lines.extend(waiting_line(&added));
    let files = results.iter().map(|(file, added)| file_line(file, added));
    lines.extend(at_most(files.collect()));
    let unscanned: Vec<String> = added
        .iter()
        .filter(|(_, _, _, unscanned)| *unscanned)
        .map(|(file, ..)| file.path.clone())
        .collect();
    if !unscanned.is_empty() {
        lines.push(format!(
            "Google hasn't scanned these for viruses: {}",
            at_most(unscanned).join(", ")
        ));
    }
    lines.extend(skipped_line(listing));
    lines.join("\n")
}

/// "Lectures: 20 files added to C:\…\Lectures, 1 not added, 45.0 MiB in all".
fn summary_line(
    listing: &FolderListing,
    folder: &Path,
    asked: usize,
    added: &[(&FolderFile, &DownloadSummary, Option<u64>, bool)],
) -> String {
    let mut parts = vec![format!(
        "{}: {} added to {}",
        listing.name,
        count_text(added.len(), "file"),
        folder.display()
    )];
    if asked > added.len() {
        parts.push(format!("{} not added", asked - added.len()));
    }
    let known: Vec<u64> = added.iter().filter_map(|(_, _, size, _)| *size).collect();
    if !known.is_empty() {
        parts.push(format!("{} in all", size_text(Some(known.iter().sum()))));
    }
    if added.len() > known.len() {
        let unknown = count_text(added.len() - known.len(), "size");
        parts.push(format!("{unknown} not known yet"));
    }
    format!("{}.", parts.join(", "))
}

/// One line for all the files that wait for the user's OK.
fn waiting_line(added: &[(&FolderFile, &DownloadSummary, Option<u64>, bool)]) -> Option<String> {
    let waiting: Vec<&DownloadSummary> = added
        .iter()
        .map(|(_, download, ..)| *download)
        .filter(|d| d.status == DownloadStatus::Waiting)
        .collect();
    let why = wait_text(waiting.first()?.wait_reason.as_ref()?);
    let ids: Vec<&str> = waiting.iter().map(|d| d.id.as_str()).collect();
    Some(format!(
        "Waiting for the user's OK ({why}): {}. {WAITING_HINT}",
        ids.join(", ")
    ))
}

fn file_line(file: &FolderFile, added: &Added) -> String {
    match added {
        Added::Yes { download, size, .. } => format!(
            "{} → {}: {} · {}",
            file.path,
            state(download),
            download.id,
            size_text(*size)
        ),
        Added::No(why) => format!("{} → not added: {why}", file.path),
        Added::Have(line) => format!("{} → {line}", file.path),
    }
}

fn state(download: &DownloadSummary) -> &'static str {
    match download.status {
        DownloadStatus::Waiting => "waiting",
        DownloadStatus::Queued => "queued",
        DownloadStatus::Failed => "failed",
        _ => "started",
    }
}

fn fields(file: &FolderFile, added: &Added) -> Value {
    match added {
        Added::Yes {
            download,
            size,
            unscanned,
        } => json!({
            "path": file.path, "result": state(download), "id": download.id,
            "size_bytes": size, "unscanned": unscanned,
        }),
        Added::No(why) => json!({ "path": file.path, "result": "not_added", "message": why }),
        Added::Have(line) => {
            json!({ "path": file.path, "result": "already_have", "message": line })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(paths: &[&str]) -> FolderListing {
        FolderListing {
            name: "Lectures".to_string(),
            files: paths
                .iter()
                .map(|path| FolderFile {
                    path: path.to_string(),
                    link: format!("https://drive.google.com/file/d/{path}/view"),
                })
                .collect(),
            ..FolderListing::default()
        }
    }

    fn many(n: usize) -> FolderListing {
        let names: Vec<String> = (0..n).map(|i| format!("f{i}.bin")).collect();
        listing(&names.iter().map(String::as_str).collect::<Vec<_>>())
    }

    fn picked(listing: &FolderListing, files: &[&str]) -> Result<Vec<String>, String> {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        match pick_files(listing, Some(&files), false) {
            Pick::All(found) => Ok(found.iter().map(|f| f.path.clone()).collect()),
            Pick::Ask => Err("ask".to_string()),
            Pick::Wrong(why) => Err(why),
        }
    }

    #[test]
    fn up_to_20_files_start_and_more_need_a_yes() {
        let count = |n: usize, all: bool| match pick_files(&many(n), None, all) {
            Pick::All(files) => Some(files.len()),
            _ => None,
        };
        assert_eq!(count(20, false), Some(20));
        assert_eq!(count(21, false), None);
        assert_eq!(pick_files(&many(21), None, false), Pick::Ask);
        assert_eq!(count(21, true), Some(21));
    }

    #[test]
    fn files_are_found_by_path_by_name_and_whatever_the_case() {
        let folder = listing(&[
            "intro.pdf",
            "Week 1/notes.pdf",
            "Week 2/notes.pdf",
            "Week 2/x.zip",
        ]);
        for (asked, found) in [
            ("intro.pdf", "intro.pdf"),
            ("Week 2/notes.pdf", "Week 2/notes.pdf"),
            ("Week 2\\notes.pdf", "Week 2/notes.pdf"),
            ("x.zip", "Week 2/x.zip"),
            ("X.ZIP", "Week 2/x.zip"),
            ("week 1/NOTES.pdf", "Week 1/notes.pdf"),
            (" intro.pdf ", "intro.pdf"),
        ] {
            assert_eq!(
                picked(&folder, &[asked]),
                Ok(vec![found.to_string()]),
                "{asked}"
            );
        }
        assert_eq!(
            picked(&folder, &["x.zip", "Week 2/x.zip"]).unwrap().len(),
            1
        );
    }

    #[test]
    fn the_exact_name_wins_over_another_case() {
        let folder = listing(&["a.txt", "A.TXT"]);
        assert_eq!(picked(&folder, &["A.TXT"]), Ok(vec!["A.TXT".to_string()]));
    }

    #[test]
    fn a_name_that_is_missing_or_not_told_apart_adds_nothing() {
        let folder = listing(&["Week 1/notes.pdf", "Week 2/notes.pdf", "a.zip"]);
        let why = picked(&folder, &["a.zip", "gone.pdf", "notes.pdf"]).unwrap_err();
        assert!(why.contains("Not in this folder: gone.pdf."), "{why}");
        assert!(
            why.contains("In more than one subfolder, so give the path: notes.pdf."),
            "{why}"
        );
        assert!(picked(&folder, &[])
            .unwrap_err()
            .contains("No files were named"));
    }

    #[test]
    fn named_files_start_from_a_big_folder_without_asking() {
        assert_eq!(picked(&many(300), &["f299.bin"]).unwrap().len(), 1);
    }
}
