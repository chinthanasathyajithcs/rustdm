//! Google Drive, Dropbox and OneDrive links: what one is, and the address its
//! file is really at (spec MCP1b, section 5). Nothing here uses the network.

pub mod folder;
pub mod pages;

use crate::template::sanitize_component;
use url::Url;

pub const GOOGLE_DOC_HINT: &str =
    "This is a Google Doc, not a file. Open it and use File, Download, or ask for a PDF.";
pub const ONEDRIVE_HINT: &str = "OneDrive links aren't supported yet. Download it in the browser, where the rustdm extension catches it.";
pub const FOLDER_HINT: &str =
    "Folders can be downloaded through Claude for now. Paste a file's link instead.";

/// What a link to one of these sites is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudLink {
    DriveFile {
        id: String,
        /// Older links carry a second key.
        resource_key: Option<String>,
    },
    DriveFolder {
        id: String,
        resource_key: Option<String>,
    },
    /// A Google Doc, Sheet or Slides: not a file until Google converts it.
    GoogleDoc,
    DropboxFile {
        /// From the link; Dropbox gives no name with the file.
        name: Option<String>,
    },
    /// Comes as one zip.
    DropboxFolder,
    OneDrive,
}

/// What `url` is, if it is a share link of one of these sites.
pub fn recognise(url: &Url) -> Option<CloudLink> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let parts: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match host.as_str() {
        "drive.google.com" => google_drive(url, &parts),
        "drive.usercontent.google.com" if parts == ["download"] => {
            drive_file(query(url, "id")?, url)
        }
        "docs.google.com" => google_docs(url, &parts),
        "dropbox.com" | "www.dropbox.com" => dropbox(url, &parts),
        "1drv.ms" if !parts.is_empty() => Some(CloudLink::OneDrive),
        "onedrive.live.com" if parts.first() != Some(&"download") => Some(CloudLink::OneDrive),
        _ => None,
    }
}

fn google_drive(url: &Url, parts: &[&str]) -> Option<CloudLink> {
    match parts {
        ["file", "d", id, ..] | ["file", "u", _, "d", id, ..] => drive_file(id.to_string(), url),
        ["open"] | ["uc"] => drive_file(query(url, "id")?, url),
        ["drive", "folders", id, ..] | ["drive", "u", _, "folders", id, ..] => {
            drive_folder(id.to_string(), url)
        }
        ["embeddedfolderview"] => drive_folder(query(url, "id")?, url),
        _ => None,
    }
}

/// A Google Doc, or an Office file that Drive opens in Google Docs.
fn google_docs(url: &Url, parts: &[&str]) -> Option<CloudLink> {
    let ["document" | "spreadsheets" | "presentation", rest @ ..] = parts else {
        return None;
    };
    let (["d", id, ..] | ["u", _, "d", id, ..]) = rest else {
        return None;
    };
    if query(url, "rtpof").as_deref() == Some("true") {
        return drive_file(id.to_string(), url);
    }
    is_id(id).then_some(CloudLink::GoogleDoc)
}

fn dropbox(url: &Url, parts: &[&str]) -> Option<CloudLink> {
    let named = |name: &str| CloudLink::DropboxFile {
        name: safe_name(name),
    };
    let folder = || match query(url, "preview") {
        Some(file) => CloudLink::DropboxFile {
            name: non_empty(sanitize_component(&file)),
        },
        None => CloudLink::DropboxFolder,
    };
    match parts {
        ["s", _] => Some(CloudLink::DropboxFile { name: None }),
        ["s", _, name] | ["scl", "fi", _, name] => Some(named(name)),
        ["scl", "fo", _, _] | ["sh", _, _] => Some(folder()),
        ["scl", "fo", _, _, .., name] | ["sh", _, _, .., name] => Some(named(name)),
        _ => None,
    }
}

fn drive_file(id: String, url: &Url) -> Option<CloudLink> {
    is_id(&id).then(|| CloudLink::DriveFile {
        id,
        resource_key: resource_key(url),
    })
}

fn drive_folder(id: String, url: &Url) -> Option<CloudLink> {
    is_id(&id).then(|| CloudLink::DriveFolder {
        id,
        resource_key: resource_key(url),
    })
}

/// What Google's ids look like: anything else is not one, and stays out of the
/// addresses built from it.
fn is_id(text: &str) -> bool {
    (10..=200).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn resource_key(url: &Url) -> Option<String> {
    query(url, "resourcekey").filter(|key| !key.is_empty())
}

fn query(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

/// A path segment as a plain file name.
fn safe_name(segment: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(segment).decode_utf8_lossy();
    non_empty(sanitize_component(&decoded))
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// `url` with `dl=1`, which makes Dropbox send the file instead of its page.
fn with_dl(url: &Url, base: &Url) -> Url {
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "dl" && key != "raw")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let mut address = base.clone();
    address.set_path(url.path());
    address
        .query_pairs_mut()
        .clear()
        .extend_pairs(kept)
        .append_pair("dl", "1");
    address
}

fn same_site(a: &Url, b: &Url) -> bool {
    a.origin() == b.origin()
}

/// Where the sites are; tests point these at a server of their own.
#[derive(Clone, Debug)]
pub struct CloudHosts {
    pub drive_files: Url,
    pub drive_folders: Url,
    pub dropbox: Url,
    /// The host of Google's sign-in page.
    pub sign_in: String,
    pub limits: folder::FolderLimits,
    /// GitHub, whose project links give a release's files (N1e).
    pub github: Url,
    /// GitHub's API.
    pub github_api: Url,
}

impl Default for CloudHosts {
    fn default() -> Self {
        let site = |text: &str| Url::parse(text).expect("a fixed address");
        Self {
            drive_files: site("https://drive.usercontent.google.com/"),
            drive_folders: site("https://drive.google.com/"),
            dropbox: site("https://www.dropbox.com/"),
            sign_in: "accounts.google.com".to_string(),
            limits: folder::FolderLimits::default(),
            github: site("https://github.com/"),
            github_api: site("https://api.github.com/"),
        }
    }
}

impl CloudHosts {
    /// The address of a Drive file. `confirm` passes Google's "can't scan this
    /// file for viruses" page.
    pub fn drive_file(&self, id: &str, resource_key: Option<&str>, confirm: bool) -> Url {
        let mut url = self.drive_files.clone();
        url.set_path("/download");
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("id", id)
                .append_pair("export", "download");
            if confirm {
                pairs.append_pair("confirm", "t");
            }
            if let Some(key) = resource_key {
                pairs.append_pair("resourcekey", key);
            }
        }
        url
    }

    /// The public page that lists a Drive folder.
    pub fn drive_folder(&self, id: &str, resource_key: Option<&str>) -> Url {
        let mut url = self.drive_folders.clone();
        url.set_path("/embeddedfolderview");
        url.query_pairs_mut().append_pair("id", id);
        if let Some(key) = resource_key {
            url.query_pairs_mut().append_pair("resourcekey", key);
        }
        url
    }

    /// The direct address, and the name to save as when the link has one, for
    /// a file or a Dropbox folder.
    pub fn direct(&self, url: &Url) -> Option<(Url, Option<String>)> {
        match recognise(url)? {
            CloudLink::DriveFile { id, resource_key } => {
                Some((self.drive_file(&id, resource_key.as_deref(), true), None))
            }
            CloudLink::DropboxFile { name } => Some((with_dl(url, &self.dropbox), name)),
            CloudLink::DropboxFolder => Some((with_dl(url, &self.dropbox), None)),
            CloudLink::DriveFolder { .. } | CloudLink::GoogleDoc | CloudLink::OneDrive => None,
        }
    }

    /// True for an address `direct` built.
    pub fn is_direct(&self, url: &Url) -> bool {
        let drive = same_site(url, &self.drive_files)
            && url.path() == "/download"
            && query(url, "id").is_some();
        let dropbox = same_site(url, &self.dropbox) && query(url, "dl").as_deref() == Some("1");
        drive || dropbox
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "1AbC-def_GHIjklMNOpqrSTUvwxYZ01234";

    fn direct(link: &str) -> Option<(String, Option<String>)> {
        CloudHosts::default()
            .direct(&Url::parse(link).unwrap())
            .map(|(url, name)| (url.to_string(), name))
    }

    fn kind(link: &str) -> Option<CloudLink> {
        recognise(&Url::parse(link).unwrap())
    }

    #[test]
    fn every_drive_file_form_is_the_same_file() {
        let wanted = format!(
            "https://drive.usercontent.google.com/download?id={ID}&export=download&confirm=t"
        );
        for link in [
            format!("https://drive.google.com/file/d/{ID}/view?usp=sharing"),
            format!("https://drive.google.com/file/d/{ID}"),
            format!("https://drive.google.com/file/u/0/d/{ID}/edit?authuser=1"),
            format!("https://drive.google.com/open?id={ID}"),
            format!("https://drive.google.com/uc?export=download&id={ID}"),
            format!(
                "https://drive.usercontent.google.com/download?id={ID}&export=download&confirm=t"
            ),
            format!("http://drive.google.com/file/d/{ID}/view"),
            format!("https://DRIVE.GOOGLE.COM/file/d/{ID}/view"),
            format!("https://docs.google.com/document/d/{ID}/edit?usp=drive_web&rtpof=true"),
            format!("https://docs.google.com/spreadsheets/u/1/d/{ID}/edit?rtpof=true&sd=true"),
        ] {
            assert_eq!(direct(&link), Some((wanted.clone(), None)), "{link}");
        }
    }

    #[test]
    fn an_older_links_resource_key_is_kept() {
        let key = "&resourcekey=0-abc";
        let (file, _) = direct(&format!(
            "https://drive.google.com/file/d/{ID}/view?usp=x{key}"
        ))
        .unwrap();
        assert!(file.ends_with(key), "{file}");
        let hosts = CloudHosts::default();
        assert_eq!(
            hosts.drive_folder(ID, Some("0-abc")).as_str(),
            format!("https://drive.google.com/embeddedfolderview?id={ID}{key}")
        );
    }

    #[test]
    fn a_file_can_be_asked_for_without_passing_the_warning() {
        assert_eq!(
            CloudHosts::default().drive_file(ID, None, false).as_str(),
            format!("https://drive.usercontent.google.com/download?id={ID}&export=download")
        );
    }

    #[test]
    fn drive_folders() {
        for link in [
            format!("https://drive.google.com/drive/folders/{ID}"),
            format!("https://drive.google.com/drive/u/1/folders/{ID}?usp=sharing"),
            format!("https://drive.google.com/embeddedfolderview?id={ID}#list"),
        ] {
            assert_eq!(
                kind(&link),
                Some(CloudLink::DriveFolder {
                    id: ID.to_string(),
                    resource_key: None
                }),
                "{link}"
            );
            assert_eq!(direct(&link), None, "{link}");
        }
    }

    #[test]
    fn google_docs_are_not_files() {
        for part in ["document", "spreadsheets", "presentation"] {
            let link = format!("https://docs.google.com/{part}/d/{ID}/edit?usp=sharing");
            assert_eq!(kind(&link), Some(CloudLink::GoogleDoc), "{link}");
            assert_eq!(direct(&link), None);
        }
    }

    #[test]
    fn dropbox_files_are_named_from_the_link() {
        let name = |text: &str| Some(text.to_string());
        for (link, address, saved_as) in [
            (
                "https://www.dropbox.com/scl/fi/k1/report%20v2.pdf?rlkey=r&dl=0",
                "https://www.dropbox.com/scl/fi/k1/report%20v2.pdf?rlkey=r&dl=1",
                name("report v2.pdf"),
            ),
            (
                "https://dropbox.com/s/k1/a.zip",
                "https://www.dropbox.com/s/k1/a.zip?dl=1",
                name("a.zip"),
            ),
            (
                "https://www.dropbox.com/s/k1",
                "https://www.dropbox.com/s/k1?dl=1",
                None,
            ),
            (
                "http://www.dropbox.com/scl/fo/k1/h1/a.mp4?rlkey=r",
                "https://www.dropbox.com/scl/fo/k1/h1/a.mp4?rlkey=r&dl=1",
                name("a.mp4"),
            ),
            (
                "https://www.dropbox.com/scl/fo/k1/h1?rlkey=r&preview=Drone+Shot.mp4",
                "https://www.dropbox.com/scl/fo/k1/h1?rlkey=r&preview=Drone+Shot.mp4&dl=1",
                name("Drone Shot.mp4"),
            ),
            (
                "https://www.dropbox.com/scl/fi/k1/..%2F..%2Fevil.exe?rlkey=r&raw=1",
                "https://www.dropbox.com/scl/fi/k1/..%2F..%2Fevil.exe?rlkey=r&dl=1",
                name("_.._evil.exe"),
            ),
        ] {
            assert_eq!(
                direct(link),
                Some((address.to_string(), saved_as)),
                "{link}"
            );
        }
    }

    #[test]
    fn dropbox_folders_come_as_one_zip() {
        for (link, address) in [
            (
                "https://www.dropbox.com/scl/fo/k1/h1?rlkey=r&dl=0",
                "https://www.dropbox.com/scl/fo/k1/h1?rlkey=r&dl=1",
            ),
            (
                "https://www.dropbox.com/sh/k1/h1",
                "https://www.dropbox.com/sh/k1/h1?dl=1",
            ),
        ] {
            assert_eq!(kind(link), Some(CloudLink::DropboxFolder), "{link}");
            assert_eq!(direct(link), Some((address.to_string(), None)), "{link}");
        }
    }

    #[test]
    fn onedrive_share_links_but_not_its_direct_ones() {
        for link in [
            "https://1drv.ms/f/s!Abc",
            "https://onedrive.live.com/?id=ABC%21123",
            "https://onedrive.live.com/redir?resid=ABC",
        ] {
            assert_eq!(kind(link), Some(CloudLink::OneDrive), "{link}");
        }
        assert_eq!(kind("https://onedrive.live.com/download?resid=ABC"), None);
    }

    #[test]
    fn lookalikes_and_bad_ids_are_nothing() {
        let short = "a".repeat(9);
        let long = "a".repeat(201);
        for link in [
            format!("https://drive.google.com.evil.com/file/d/{ID}/view"),
            format!("https://evil.com/?u=drive.google.com/file/d/{ID}"),
            format!("https://drive.google.com@evil.com/file/d/{ID}/view"),
            format!("ftp://drive.google.com/file/d/{ID}/view"),
            format!("https://drive.google.com/file/d/{short}/view"),
            format!("https://drive.google.com/open?id={long}"),
            "https://drive.google.com/open?id=%2e%2e%2f%2e%2e%2fabcdef".to_string(),
            "https://drive.google.com/".to_string(),
            "https://drive.google.com/drive/my-drive".to_string(),
            "https://www.dropbox.com/home".to_string(),
            "https://www.dropbox.com/scl/fo/k1".to_string(),
            "https://example.com/folders/a.zip".to_string(),
        ] {
            assert_eq!(kind(&link), None, "{link}");
            assert_eq!(direct(&link), None, "{link}");
        }
    }

    #[test]
    fn a_direct_address_stays_itself_and_is_known_as_one() {
        let hosts = CloudHosts::default();
        for link in [
            format!("https://drive.google.com/file/d/{ID}/view"),
            "https://www.dropbox.com/scl/fi/k1/a.pdf?rlkey=r&dl=0".to_string(),
            "https://www.dropbox.com/sh/k1/h1".to_string(),
        ] {
            let link = Url::parse(&link).unwrap();
            let (address, name) = hosts.direct(&link).unwrap();
            assert_eq!(hosts.direct(&address), Some((address.clone(), name)));
            assert!(hosts.is_direct(&address), "{address}");
            assert!(!hosts.is_direct(&link), "{link}");
        }
        assert!(!hosts.is_direct(&Url::parse("https://example.com/download?id=1").unwrap()));
    }
}
