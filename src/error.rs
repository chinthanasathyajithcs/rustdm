use thiserror::Error;

#[derive(Error, Debug)]
pub enum Error {
    #[error("download cancelled")]
    Cancelled,
    #[error("{}", link_status_message(*.status))]
    LinkExpired { status: u16 },
    #[error("the link opened a web page, not a file")]
    WebPage,
    /// The site answered with a check that only a real browser passes
    /// (Cloudflare's "Just a moment…"). rustdm doesn't try to get past it.
    #[error("the site checks for a real browser first; open the link in your browser and download it there")]
    BrowserCheck,
    /// A public link an AI app gave redirects to this computer or the home
    /// network. It is not opened; the user can add the link themselves.
    #[error("the link leads to {host}, on this computer or the home network, where AI apps may not go by themselves; add the link yourself if you trust it")]
    HomeRedirect { host: String },
    /// The server is too busy (429 or 503), and wants to be asked again only
    /// after `wait`.
    #[error("the server is busy (HTTP {status})")]
    Busy {
        status: u16,
        wait: Option<std::time::Duration>,
    },
    /// Google or Dropbox answered with a page instead of the file. Shown to the
    /// user as it is.
    #[error("{0}")]
    CloudPage(&'static str),
    /// The link is an HLS playlist: it is read as a video, not saved as a file.
    #[error("the link is a video playlist")]
    Playlist,
    #[error("server file changed between sessions")]
    FileChanged,
    /// The finished file's SHA-256 is not the one the download came with.
    #[error("The file doesn't match the checksum you gave; it was kept at {} so you can look.", .path.display())]
    ChecksumMismatch { path: std::path::PathBuf },
    /// The finished file could not be read to check its SHA-256.
    #[error("Couldn't check the file: {0}.")]
    CheckFailed(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("state error: {0}")]
    State(String),
    /// A helper tool (yt-dlp, ffmpeg, deno) could not be fetched or installed.
    /// `message` is shown to the user as it is; `transient` marks trouble that
    /// may go away by itself.
    #[error("{message}")]
    Tool { message: String, transient: bool },
    /// A video page could not be read, or has no video rustdm can download.
    /// `message` is shown to the user as it is; `transient` marks trouble that
    /// may go away by itself.
    #[error("{message}")]
    Video { message: String, transient: bool },
    #[error("insufficient disk space on {target}: required {required} bytes, available {available} bytes")]
    InsufficientDiskSpace {
        target: String,
        required: u64,
        available: u64,
    },
    #[error("{}", http_message(.0))]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// What went wrong on the way to the server, in the user's words. The link is
/// left out: the download shows it already, and it may hold a token.
fn http_message(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "the server doesn't answer"
    } else if e.is_connect() {
        "can't reach the server"
    } else if e.is_redirect() {
        "the link leads around in a circle"
    } else if e.is_builder() {
        "this link can't be opened"
    } else {
        "the connection to the server was lost"
    }
}

/// Statuses that mean this link will not work as it is: stop at once, no retry.
pub fn is_link_status(status: u16) -> bool {
    matches!(status, 401 | 403 | 404 | 410)
}

/// What to tell the user when `status` stopped a download.
pub fn link_status_message(status: u16) -> String {
    if status == 401 {
        format!("link needs sign-in (HTTP {status})")
    } else {
        format!("link expired or removed (HTTP {status})")
    }
}

/// What to tell the user when the site refused a download's browser cookies.
pub fn sign_in_expired_message(status: u16) -> String {
    format!("sign-in expired (HTTP {status}); {START_AGAIN_FROM_BROWSER}")
}

/// What to tell the user when a download with cookies was answered with a web
/// page. It may be a sign-in page, or the link may just lead to a page: browser
/// cookies ride along on almost every caught download, so neither is assumed.
pub fn web_page_with_cookies_message() -> String {
    "the link opened a web page, not a file; \
     if the site wants you to sign in, sign in and start the download again from the browser"
        .to_string()
}

/// What to tell the user when the saved cookies ran out while the daemon was off.
pub fn sign_in_lapsed_message() -> String {
    format!("sign-in expired (the saved cookies have run out); {START_AGAIN_FROM_BROWSER}")
}

/// What to tell the user when a restart could not bring back a download's cookies.
pub fn saved_sign_in_unreadable_message() -> String {
    format!("saved sign-in could not be read; {START_AGAIN_FROM_BROWSER}")
}

const START_AGAIN_FROM_BROWSER: &str = "start the download again from the browser to continue it";

/// Statuses that mean the site did not accept the sign-in a download brought.
pub fn is_sign_in_status(status: u16) -> bool {
    matches!(status, 401 | 403)
}

impl Error {
    /// Network or server trouble that may go away by itself, so the download is
    /// worth trying again later. Disk, permission, and changed-file problems are not.
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Http(_) | Error::Protocol(_) | Error::Busy { .. } => true,
            Error::Tool { transient, .. } | Error::Video { transient, .. } => *transient,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_could_not_be_checked_is_one_full_sentence() {
        assert_eq!(
            Error::CheckFailed("access denied".to_string()).to_string(),
            "Couldn't check the file: access denied."
        );
    }

    #[tokio::test]
    async fn network_trouble_is_told_in_plain_words_without_the_link() {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let link = "http://127.0.0.1:1/file.zip?token=secret";
        let e = Error::from(client.get(link).send().await.unwrap_err());
        assert_eq!(e.to_string(), "can't reach the server");
        let e = Error::from(client.get("not a link").send().await.unwrap_err());
        assert_eq!(e.to_string(), "this link can't be opened");
    }

    #[test]
    fn only_network_and_server_errors_are_transient() {
        assert!(Error::Protocol("status 500".into()).is_transient());
        assert!(!Error::FileChanged.is_transient());
        assert!(!Error::LinkExpired { status: 404 }.is_transient());
        assert!(!Error::BrowserCheck.is_transient(), "waiting won't pass it");
        assert!(!Error::Cancelled.is_transient());
        assert!(!Error::WebPage.is_transient());
        assert!(!Error::CloudPage("no").is_transient());
        assert!(Error::Video {
            message: "slow".into(),
            transient: true
        }
        .is_transient());
        assert!(!Error::Video {
            message: "gone".into(),
            transient: false
        }
        .is_transient());
        let disk_full = std::io::Error::new(std::io::ErrorKind::StorageFull, "full");
        assert!(!Error::Io(disk_full).is_transient());
        assert!(!Error::InsufficientDiskSpace {
            target: "C:".into(),
            required: 2,
            available: 1
        }
        .is_transient());
    }

    #[test]
    fn a_video_error_shows_its_message_as_it_is() {
        let error = Error::Video {
            message: "This is a live stream.".into(),
            transient: false,
        };
        assert_eq!(error.to_string(), "This is a live stream.");
    }

    #[test]
    fn a_401_says_the_link_needs_sign_in() {
        assert_eq!(link_status_message(401), "link needs sign-in (HTTP 401)");
        assert_eq!(
            link_status_message(403),
            "link expired or removed (HTTP 403)"
        );
        assert_eq!(
            Error::LinkExpired { status: 401 }.to_string(),
            "link needs sign-in (HTTP 401)"
        );
    }

    #[test]
    fn only_these_statuses_stop_a_download_at_once() {
        for status in [401, 403, 404, 410] {
            assert!(is_link_status(status));
        }
        for status in [200, 400, 429, 500, 503] {
            assert!(!is_link_status(status));
        }
    }
}
