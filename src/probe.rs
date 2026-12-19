use crate::cancel::{or_cancel, sleep_or_cancel};
use crate::engine::Progress;
use crate::error::{is_link_status, Error};
use crate::home_network::home_redirect;
use crate::retry::{backoff_delay, retry_after_secs, RetryCause, MAX_SEGMENT_ATTEMPTS};
use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
    LAST_MODIFIED, RANGE, RETRY_AFTER,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validator {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub final_url: url::Url,
    pub total: Option<u64>,
    pub ranges_supported: bool,
    pub validator: Validator,
    pub content_disposition: Option<String>,
    pub content_type: Option<String>,
}

/// Content types of an HLS playlist.
const HLS_TYPES: [&str; 4] = [
    "application/vnd.apple.mpegurl",
    "application/x-mpegurl",
    "audio/mpegurl",
    "audio/x-mpegurl",
];

/// True on the sites of Google Drive's and Dropbox's files.
fn is_file_site(url: &url::Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    matches!(
        host,
        "accounts.google.com"
            | "drive.google.com"
            | "drive.usercontent.google.com"
            | "dropbox.com"
            | "www.dropbox.com"
    ) || host.ends_with(".dl.dropboxusercontent.com")
}

/// File name endings that show the user asked for a web page on purpose.
const PAGE_EXTENSIONS: [&str; 4] = [".html", ".htm", ".xhtml", ".mhtml"];

/// True when the link's own name says it is a page (`.html`, `.htm`…).
pub fn names_a_page(link: &str) -> bool {
    url::Url::parse(link).is_ok_and(|u| {
        let path = u.path().to_ascii_lowercase();
        PAGE_EXTENSIONS.iter().any(|ext| path.ends_with(ext))
    })
}

impl Probe {
    /// True when the server answered with a web page and the link doesn't name
    /// one: a sign-in screen or a video's watch page, not the file wanted.
    pub fn is_unwanted_web_page(&self) -> bool {
        if !self.is_web_page_type() {
            return false;
        }
        if is_file_site(&self.final_url) {
            // They name their own pages as they like: a file comes as one.
            let sent_as = self.content_disposition.as_deref().unwrap_or_default();
            return !sent_as
                .trim()
                .to_ascii_lowercase()
                .starts_with("attachment");
        }
        let path = self.final_url.path().to_ascii_lowercase();
        !PAGE_EXTENSIONS.iter().any(|ext| path.ends_with(ext))
    }

    /// True for an HLS playlist: an HLS content type, or a link ending in
    /// `.m3u8` that did not open a web page (spec 1c, section 6.1).
    pub fn is_hls_playlist(&self) -> bool {
        if HLS_TYPES.contains(&self.media_type().as_str()) {
            return true;
        }
        !self.is_web_page_type()
            && self
                .final_url
                .path()
                .to_ascii_lowercase()
                .ends_with(".m3u8")
    }

    pub fn is_web_page_type(&self) -> bool {
        matches!(
            self.media_type().as_str(),
            "text/html" | "application/xhtml+xml"
        )
    }

    /// The content type without its parameters, in lower case; empty when none.
    fn media_type(&self) -> String {
        let content_type = self.content_type.as_deref().unwrap_or_default();
        content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    }
}

pub fn parse_content_range_total(value: &str) -> Option<u64> {
    let s = value.trim();
    let (_range_part, total_str) = s.rsplit_once('/')?;
    let total_str = total_str.trim();
    if total_str == "*" {
        None
    } else {
        total_str.parse::<u64>().ok()
    }
}

pub async fn probe(client: &reqwest::Client, url: &url::Url) -> Result<Probe, Error> {
    probe_with_cancel(client, url, None).await
}

/// `probe`, stopping with `Error::Cancelled` as soon as `cancel` turns true. A
/// server that has gone silent would otherwise hold a pause or cancel for
/// every attempt's connection timeout and the waits between them.
pub async fn probe_with_cancel(
    client: &reqwest::Client,
    url: &url::Url,
    cancel: Option<&watch::Receiver<bool>>,
) -> Result<Probe, Error> {
    probe_for(client, url, cancel, None).await
}

/// `probe_with_cancel`, noting on `progress` why each failed attempt is retried.
pub async fn probe_for(
    client: &reqwest::Client,
    url: &url::Url,
    cancel: Option<&watch::Receiver<bool>>,
    progress: Option<&Progress>,
) -> Result<Probe, Error> {
    probe_until(client, url, cancel, progress, OnBusy::Wait).await
}

/// `probe`, but a busy server is told with `Error::Busy` at once: the caller
/// has more to ask of it and waits for all of that together.
pub async fn probe_unless_busy(client: &reqwest::Client, url: &url::Url) -> Result<Probe, Error> {
    probe_until(client, url, None, None, OnBusy::Tell).await
}

/// What to do when the server says it is busy (429 or 503).
#[derive(Clone, Copy, PartialEq, Eq)]
enum OnBusy {
    /// Wait as long as it asks, then try again.
    Wait,
    /// Give `Error::Busy`.
    Tell,
}

async fn probe_until(
    client: &reqwest::Client,
    url: &url::Url,
    cancel: Option<&watch::Receiver<bool>>,
    progress: Option<&Progress>,
    on_busy: OnBusy,
) -> Result<Probe, Error> {
    let note = |cause, wait| {
        if let Some(p) = progress {
            p.note_retry(cause, wait);
        }
    };
    let mut attempt = 0u32;
    let res = loop {
        let request = client
            .get(url.clone())
            .header(RANGE, "bytes=0-0")
            .header(ACCEPT_ENCODING, "identity")
            .send();
        let response = match or_cancel(request, cancel).await? {
            Ok(r) => r,
            Err(e) => {
                if let Some(host) = home_redirect(&e) {
                    return Err(Error::HomeRedirect { host });
                }
                attempt += 1;
                if attempt >= MAX_SEGMENT_ATTEMPTS {
                    return Err(Error::Http(e));
                }
                let wait = backoff_delay(attempt, fastrand::f64());
                note(RetryCause::of_failed_request(&e), wait);
                sleep_or_cancel(wait, cancel).await?;
                continue;
            }
        };

        if is_browser_check(response.headers()) {
            return Err(Error::BrowserCheck);
        }
        let status_code = response.status().as_u16();
        if status_code == 429 || status_code == 503 {
            let asked_wait = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(retry_after_secs);
            if on_busy == OnBusy::Tell {
                return Err(Error::Busy {
                    status: status_code,
                    wait: asked_wait,
                });
            }
            attempt += 1;
            if attempt >= MAX_SEGMENT_ATTEMPTS {
                return Err(Error::Protocol(format!(
                    "probe received status {status_code} after {MAX_SEGMENT_ATTEMPTS} attempts"
                )));
            }
            let delay = asked_wait.unwrap_or_else(|| backoff_delay(attempt, fastrand::f64()));
            note(
                RetryCause::Busy {
                    status: status_code,
                },
                delay,
            );
            sleep_or_cancel(delay, cancel).await?;
            continue;
        }

        break response;
    };

    let status = res.status();
    let status_code = status.as_u16();

    if is_link_status(status_code) {
        return Err(Error::LinkExpired {
            status: status_code,
        });
    }

    let final_url = res.url().clone();
    let headers = res.headers();

    // Extract strong ETag (must not start with W/ or w/)
    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.starts_with("W/") && !s.starts_with("w/"));

    let last_modified = headers
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());

    let content_disposition = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());

    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());

    let (ranges_supported, total) = match status_code {
        206 => {
            let total = headers
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total);
            (true, total)
        }
        200 => {
            let total = headers
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());
            (false, total)
        }
        416 => (false, None),
        _ if status.is_success() => (false, None),
        code => {
            return Err(Error::Protocol(format!(
                "probe received unexpected status {code}"
            )))
        }
    };

    drop(res);

    Ok(Probe {
        final_url,
        total,
        ranges_supported,
        validator: Validator {
            etag,
            last_modified,
        },
        content_disposition,
        content_type,
    })
}

/// Whether the answer is a check only a real browser passes: Cloudflare
/// marks its "Just a moment…" pages with `cf-mitigated: challenge`.
pub fn is_browser_check(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get("cf-mitigated")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("challenge"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe_of(url: &str, content_type: Option<&str>) -> Probe {
        Probe {
            final_url: url::Url::parse(url).unwrap(),
            total: None,
            ranges_supported: false,
            validator: Validator::default(),
            content_disposition: None,
            content_type: content_type.map(str::to_string),
        }
    }

    #[test]
    fn html_without_a_page_name_is_an_unwanted_web_page() {
        for content_type in [
            "text/html",
            "TEXT/HTML; charset=UTF-8",
            " text/html ;charset=utf-8",
            "application/xhtml+xml",
        ] {
            let probe = probe_of("http://example.com/watch?v=1", Some(content_type));
            assert!(probe.is_unwanted_web_page(), "{content_type}");
        }
    }

    #[test]
    fn a_page_from_google_or_dropbox_is_never_the_file_whatever_the_link_ends_in() {
        for url in [
            "https://www.dropbox.com/scl/fi/dead/report.html?dl=1",
            "https://accounts.google.com/signin/a.html",
            "https://drive.usercontent.google.com/a.htm",
        ] {
            assert!(
                probe_of(url, Some("text/html")).is_unwanted_web_page(),
                "{url}"
            );
        }
    }

    #[test]
    fn a_page_google_or_dropbox_sends_as_a_file_is_the_file() {
        for url in [
            "https://drive.usercontent.google.com/download?id=x",
            "https://x.dl.dropboxusercontent.com/cd/0/inline/Abc",
        ] {
            let mut found = probe_of(url, Some("text/html"));
            found.content_disposition = Some("Attachment; filename=\"page.html\"".to_string());
            assert!(!found.is_unwanted_web_page(), "{url}");
        }
        // Elsewhere nothing changes.
        let mut found = probe_of("http://example.com/x", Some("text/html"));
        found.content_disposition = Some("attachment".to_string());
        assert!(found.is_unwanted_web_page());
    }

    #[test]
    fn a_page_file_name_means_the_page_is_wanted() {
        for path in ["a.html", "A.HTM", "a.xhtml", "a.mhtml"] {
            let probe = probe_of(&format!("http://example.com/{path}?x=1"), Some("text/html"));
            assert!(!probe.is_unwanted_web_page(), "{path}");
        }
    }

    #[test]
    fn other_or_missing_content_types_are_not_web_pages() {
        let url = "http://example.com/file";
        assert!(!probe_of(url, Some("application/octet-stream")).is_unwanted_web_page());
        assert!(!probe_of(url, Some("text/plain")).is_unwanted_web_page());
        assert!(!probe_of(url, None).is_unwanted_web_page());
    }

    #[test]
    fn hls_types_and_m3u8_links_are_playlists() {
        let any = "http://example.com/v/live";
        for content_type in [
            "application/vnd.apple.mpegurl",
            "application/x-mpegURL; charset=utf-8",
            "audio/mpegurl",
            "audio/x-mpegurl",
        ] {
            assert!(
                probe_of(any, Some(content_type)).is_hls_playlist(),
                "{content_type}"
            );
        }
        let link = "http://example.com/v/master.M3U8?tok=1";
        assert!(probe_of(link, Some("application/octet-stream")).is_hls_playlist());
        assert!(probe_of(link, None).is_hls_playlist());
        // A web page wins over the name.
        assert!(!probe_of(link, Some("text/html")).is_hls_playlist());
        assert!(!probe_of("http://example.com/a.mp4", Some("video/mp4")).is_hls_playlist());
        assert!(!probe_of(any, None).is_hls_playlist());
    }
}
