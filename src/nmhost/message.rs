//! What the extension and the host say to each other, and the shape checks on it.
//! Content limits for cookies, Referer and User-Agent belong to the daemon.

use crate::find::links::{SeenLink, SeenPage, MAX_SEEN_LINKS};
use crate::ipc::protocol::{AddDownloadParams, AddedBy};
use crate::request_context::RequestContext;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Version of this message protocol, reported by `ping`.
pub const PROTOCOL_VERSION: u32 = 1;
/// Longest URL the host passes on.
pub const MAX_URL_BYTES: usize = 8 * 1024;
/// Longest file name the host passes on.
pub const MAX_FILENAME_BYTES: usize = 255;
/// Longest download or choice id a request may name.
pub const MAX_ID_BYTES: usize = 64;

/// The only things the extension can ask for, as they arrive. Anything else,
/// including any extra field (such as `destination`), is refused.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum WireRequest {
    Ping {
        id: u64,
    },
    Add {
        id: u64,
        url: String,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        context: Option<Map<String, Value>>,
        #[serde(default)]
        choice_id: Option<String>,
        #[serde(default)]
        page: Option<bool>,
        /// The file's size as the browser was told it, for the "Save this
        /// download" box; display only.
        #[serde(default)]
        size: Option<u64>,
        /// The part page (opened as a tab for a parts list) it came from.
        #[serde(default)]
        parts_page: Option<String>,
    },
    LookUp {
        id: u64,
        url: String,
        #[serde(default)]
        context: Option<Map<String, Value>>,
    },
    Status {
        id: u64,
        download_id: String,
    },
    ChooseQuality {
        id: u64,
        download_id: String,
        choice_id: String,
    },
    List {
        id: u64,
    },
    PauseAll {
        id: u64,
    },
    ResumeAll {
        id: u64,
    },
    Open {
        id: u64,
    },
    FindFiles {
        id: u64,
        url: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        links: Option<Vec<SeenLink>>,
    },
    PartsNext {
        id: u64,
        list: String,
        want: u64,
    },
}

/// A checked request. The context is already the daemon's own type, so its
/// content limits (cookie count, sizes, names) are enforced by the daemon.
#[derive(Debug, Clone, PartialEq)]
pub enum HostRequest {
    Ping {
        id: u64,
    },
    Add {
        id: u64,
        url: String,
        filename: Option<String>,
        context: Option<RequestContext>,
        /// A quality id from `look_up`: start with it instead of asking.
        choice_id: Option<String>,
        /// The link is a page: look it up without checking the link first.
        page: bool,
        /// The size the browser was told, shown until rdmd learns the real one.
        size: Option<u64>,
        /// The part page it came from, for rdmd's parts lists.
        parts_page: Option<String>,
    },
    /// Look a video up before the click, adding nothing (spec 1f).
    LookUp {
        id: u64,
        url: String,
        context: Option<RequestContext>,
    },
    /// How a download the browser added is doing.
    Status {
        id: u64,
        download_id: String,
    },
    /// Pick the quality of a download the browser added.
    ChooseQuality {
        id: u64,
        download_id: String,
        choice_id: String,
    },
    /// The browser's own downloads that are not done (N6 panel).
    List {
        id: u64,
    },
    /// Pause every one of the browser's running downloads.
    PauseAll {
        id: u64,
    },
    /// Resume every one of the browser's paused downloads.
    ResumeAll {
        id: u64,
    },
    /// Open the dashboard, or bring it to the front.
    Open {
        id: u64,
    },
    /// Show the files a page links to in the dashboard; `seen`, the page as
    /// the browser showed it, when the extension could read it.
    FindFiles {
        id: u64,
        url: String,
        seen: Option<SeenPage>,
    },
    /// The next pages of a parts list to open as tabs (at most 10).
    PartsNext {
        id: u64,
        list: String,
        want: usize,
    },
}

impl HostRequest {
    /// Decode one frame. On failure, returns the request id when one can be
    /// found, so the reply can still name it, and a fixed message. serde's own
    /// text is never passed on: it can quote the URL or file name.
    pub fn parse(bytes: &[u8]) -> Result<Self, (Option<u64>, String)> {
        let wire: WireRequest = serde_json::from_slice(bytes).map_err(|e| {
            let id = serde_json::from_slice::<Value>(bytes)
                .ok()
                .and_then(|v| v.get("id").and_then(Value::as_u64));
            let message = if e.is_data() {
                "invalid request: unknown type, unknown or missing field, or wrong value type"
            } else {
                "invalid request: not valid JSON"
            };
            (id, message.to_string())
        })?;
        match wire {
            WireRequest::Ping { id } => Ok(Self::Ping { id }),
            WireRequest::Add {
                id,
                url,
                filename,
                context,
                choice_id,
                page,
                size,
                parts_page,
            } => {
                let context = check_add(&url, filename.as_deref(), context)
                    .map_err(|message| (Some(id), message))?;
                if let Some(page) = &parts_page {
                    check_add(page, None, None).map_err(|m| (Some(id), m))?;
                }
                if let Some(choice) = &choice_id {
                    check_choice_id(choice).map_err(|m| (Some(id), m))?;
                }
                Ok(Self::Add {
                    id,
                    url,
                    filename,
                    context,
                    choice_id,
                    page: page == Some(true),
                    size: size.filter(|s| *s > 0),
                    parts_page,
                })
            }
            WireRequest::LookUp { id, url, context } => {
                let context = check_add(&url, None, context).map_err(|m| (Some(id), m))?;
                Ok(Self::LookUp { id, url, context })
            }
            WireRequest::Status { id, download_id } => {
                check_download_id(&download_id).map_err(|m| (Some(id), m))?;
                Ok(Self::Status { id, download_id })
            }
            WireRequest::ChooseQuality {
                id,
                download_id,
                choice_id,
            } => {
                check_download_id(&download_id).map_err(|m| (Some(id), m))?;
                check_choice_id(&choice_id).map_err(|m| (Some(id), m))?;
                Ok(Self::ChooseQuality {
                    id,
                    download_id,
                    choice_id,
                })
            }
            WireRequest::List { id } => Ok(Self::List { id }),
            WireRequest::PauseAll { id } => Ok(Self::PauseAll { id }),
            WireRequest::ResumeAll { id } => Ok(Self::ResumeAll { id }),
            WireRequest::Open { id } => Ok(Self::Open { id }),
            WireRequest::FindFiles {
                id,
                url,
                title,
                links,
            } => {
                check_add(&url, None, None).map_err(|m| (Some(id), m))?;
                let seen = links
                    .map(|links| check_seen(title, links))
                    .transpose()
                    .map_err(|m| (Some(id), m))?;
                Ok(Self::FindFiles { id, url, seen })
            }
            WireRequest::PartsNext { id, list, want } => {
                check_download_id(&list)
                    .map_err(|m| (Some(id), m.replace("download_id", "list")))?;
                Ok(Self::PartsNext {
                    id,
                    list,
                    want: want.min(10) as usize,
                })
            }
        }
    }

    pub fn id(&self) -> u64 {
        match self {
            Self::Ping { id }
            | Self::Add { id, .. }
            | Self::LookUp { id, .. }
            | Self::Status { id, .. }
            | Self::ChooseQuality { id, .. }
            | Self::List { id }
            | Self::PauseAll { id }
            | Self::ResumeAll { id }
            | Self::Open { id }
            | Self::FindFiles { id, .. }
            | Self::PartsNext { id, .. } => *id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostErrorKind {
    NotRunning,
    SpawnFailed,
    Rejected,
    Timeout,
    Duplicate,
    Invalid,
    TooLarge,
    NotFound,
    /// `look_up` found nothing to offer, or was stopped by a newer one.
    LookupFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostError {
    pub kind: HostErrorKind,
    /// The daemon's JSON-RPC error code, when the daemon was the one that refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    pub message: String,
    /// For a duplicate: the download that already has this link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostReply {
    pub id: Option<u64>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<HostError>,
}

impl HostReply {
    pub fn success(id: u64, result: Value) -> Self {
        Self {
            id: Some(id),
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn failure(
        id: Option<u64>,
        kind: HostErrorKind,
        code: Option<i32>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(HostError {
                kind,
                code,
                message: message.into(),
                existing_id: None,
            }),
        }
    }

    /// The same reply, answering request `id`.
    pub fn with_id(self, id: u64) -> Self {
        Self {
            id: Some(id),
            ..self
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        // A reply is plain data; serialising it cannot fail.
        serde_json::to_vec(self).unwrap_or_default()
    }
}

/// The links the browser saw: at most `MAX_SEEN_LINKS`, each one a link
/// `check_add` would take. rdmd keeps only http and https links of them.
fn check_seen(title: Option<String>, links: Vec<SeenLink>) -> Result<SeenPage, String> {
    if links.len() > MAX_SEEN_LINKS {
        return Err(format!("more than {MAX_SEEN_LINKS} links"));
    }
    for link in &links {
        if link.url.len() > MAX_URL_BYTES {
            return Err(format!("a link is longer than {MAX_URL_BYTES} bytes"));
        }
        if link.text.len() > MAX_URL_BYTES {
            return Err(format!(
                "a link's text is longer than {MAX_URL_BYTES} bytes"
            ));
        }
    }
    if title.as_ref().is_some_and(|t| t.len() > MAX_URL_BYTES) {
        return Err(format!("the title is longer than {MAX_URL_BYTES} bytes"));
    }
    Ok(SeenPage { title, links })
}

fn check_add(
    url: &str,
    filename: Option<&str>,
    context: Option<Map<String, Value>>,
) -> Result<Option<RequestContext>, String> {
    if url.len() > MAX_URL_BYTES {
        return Err(format!("url is longer than {MAX_URL_BYTES} bytes"));
    }
    match url::Url::parse(url) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => {}
        Ok(_) => return Err("url must start with http:// or https://".to_string()),
        Err(_) => return Err("url is not a valid web address".to_string()),
    }
    if let Some(name) = filename {
        check_filename(name)?;
    }
    context.map(typed_context).transpose()
}

/// A download id such as `dl_12`: short, letters, digits, `_` and `-` only.
pub(crate) fn check_download_id(id: &str) -> Result<(), String> {
    let fits = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if fits {
        Ok(())
    } else {
        Err(format!(
            "download_id must be 1 to {MAX_ID_BYTES} letters, digits, '_' or '-'"
        ))
    }
}

/// A choice id such as `1080-mp4`: short and without control characters.
fn check_choice_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
        return Err(format!(
            "choice_id must be 1 to {MAX_ID_BYTES} bytes without control characters"
        ));
    }
    Ok(())
}

fn check_filename(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_FILENAME_BYTES {
        return Err(format!("filename must be 1 to {MAX_FILENAME_BYTES} bytes"));
    }
    if name.contains(['/', '\\']) || name.contains("..") || name.chars().any(char::is_control) {
        return Err("filename must not contain path separators, '..' or control characters".into());
    }
    Ok(())
}

/// The context as the daemon's own type. Shape problems get fixed messages
/// that name the field only: serde's text can quote cookie values.
fn typed_context(context: Map<String, Value>) -> Result<RequestContext, String> {
    for (key, value) in &context {
        let fits = match key.as_str() {
            "cookies" => value.is_array(),
            "referer" | "user_agent" | "title" => value.is_string(),
            _ => true,
        };
        if !fits {
            return Err(format!("context.{key} has the wrong type"));
        }
    }
    serde_json::from_value(Value::Object(context))
        .map_err(|_| "context has a missing or wrongly typed field".to_string())
}

/// The `download.add` parameters for an `add` request. The host never sets a
/// destination, connection count or speed cap, so the daemon's defaults apply.
pub fn add_params(
    url: &str,
    filename: Option<&str>,
    context: Option<&RequestContext>,
    choice_id: Option<&str>,
    page: bool,
) -> AddDownloadParams {
    AddDownloadParams {
        url: url.to_string(),
        destination: None,
        filename: filename.map(str::to_string),
        connections: None,
        max_bytes_per_sec: None,
        context: context.cloned(),
        quality: None,
        added_by: Some(AddedBy::Browser),
        choice_id: choice_id.map(str::to_string),
        page: page.then_some(true),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: Value) -> Result<HostRequest, (Option<u64>, String)> {
        HostRequest::parse(value.to_string().as_bytes())
    }

    #[test]
    fn ping_and_add_parse() {
        assert_eq!(
            parse(json!({"type": "ping", "id": 1})).unwrap(),
            HostRequest::Ping { id: 1 }
        );
        let add = parse(json!({
            "type": "add", "id": 2, "url": "https://example.com/x.zip",
            "filename": "x.zip", "context": {"referer": "https://example.com/"}
        }))
        .unwrap();
        assert_eq!(add.id(), 2);
    }

    #[test]
    fn an_add_names_its_part_page_and_parts_next_asks_for_a_few() {
        let add = parse(json!({
            "type": "add", "id": 8, "url": "https://cdn.example/G.part01.rar",
            "parts_page": "https://h.example/f/1"
        }))
        .unwrap();
        assert!(
            matches!(add, HostRequest::Add { parts_page: Some(ref p), .. } if p == "https://h.example/f/1")
        );
        assert!(parse(json!({
            "type": "add", "id": 9, "url": "https://cdn.example/x", "parts_page": "file:///etc/passwd"
        }))
        .is_err());

        let next =
            parse(json!({"type": "parts_next", "id": 10, "list": "parts_1", "want": 50})).unwrap();
        assert_eq!(
            next,
            HostRequest::PartsNext {
                id: 10,
                list: "parts_1".to_string(),
                want: 10
            },
            "at most 10 at once"
        );
        assert!(parse(json!({"type": "parts_next", "id": 11, "list": "../x", "want": 1})).is_err());
    }

    #[test]
    fn find_files_carries_the_links_the_browser_saw() {
        let found = parse(json!({
            "type": "find_files", "id": 4, "url": "https://p.example/?a#key",
            "title": "Big Game",
            "links": [{"url": "https://h.example/f/1#Game.part01.rar", "text": "part 1"}]
        }))
        .unwrap();
        let HostRequest::FindFiles { id, url, seen } = found else {
            panic!("{found:?}");
        };
        assert_eq!((id, url.as_str()), (4, "https://p.example/?a#key"));
        let seen = seen.unwrap();
        assert_eq!(seen.title.as_deref(), Some("Big Game"));
        assert_eq!(seen.links[0].text, "part 1");

        let plain = parse(json!({"type": "find_files", "id": 5, "url": "https://p.example/"}));
        assert!(matches!(
            plain,
            Ok(HostRequest::FindFiles { seen: None, .. })
        ));
    }

    #[test]
    fn find_files_refuses_too_many_or_too_long_links() {
        let link = json!({"url": "https://h.example/f.zip", "text": ""});
        let many = vec![link; crate::find::links::MAX_SEEN_LINKS + 1];
        let (id, why) = parse(json!({
            "type": "find_files", "id": 6, "url": "https://p.example/", "links": many
        }))
        .unwrap_err();
        assert_eq!(id, Some(6));
        assert!(why.contains("links"), "{why}");
        let long = format!("https://h.example/{}", "x".repeat(MAX_URL_BYTES));
        assert!(parse(json!({
            "type": "find_files", "id": 7, "url": "https://p.example/",
            "links": [{"url": long, "text": ""}]
        }))
        .is_err());
    }

    #[test]
    fn an_unknown_type_is_refused_and_keeps_its_id() {
        let (id, _) = parse(json!({"type": "shutdown", "id": 7})).unwrap_err();
        assert_eq!(id, Some(7));
        let (id, _) = parse(json!({"type": "daemon.shutdown"})).unwrap_err();
        assert_eq!(id, None);
    }

    #[test]
    fn unknown_fields_are_refused_including_destination() {
        for extra in ["destination", "connections", "max_bytes_per_sec", "other"] {
            let mut message = json!({"type": "add", "id": 3, "url": "https://example.com/x"});
            message[extra] = json!("/etc");
            assert!(parse(message).is_err(), "{extra} must be refused");
        }
        assert!(parse(json!({"type": "ping", "id": 1, "url": "https://example.com"})).is_err());
    }

    #[test]
    fn error_messages_never_quote_what_the_extension_sent() {
        let secret = "https://example.com/private-token-123";
        let cases = [
            json!({"type": secret, "id": 1}),
            json!({"type": "add", "id": 1, "url": secret, "destination": secret}),
            json!({"type": "add", "id": 1, "url": 5, "filename": secret}),
            json!({"type": "add", "id": 1, "url": secret, "filename": format!("{secret}/x")}),
            json!({"type": "add", "id": 1, "url": format!("ftp://{secret}")}),
        ];
        for case in cases {
            let (_, message) = parse(case).unwrap_err();
            assert!(!message.contains("private-token"), "{message}");
        }
        let (_, message) = HostRequest::parse(b"{\"type\":\"ping\", private-token").unwrap_err();
        assert!(!message.contains("private-token"), "{message}");
    }

    #[test]
    fn garbage_is_refused() {
        assert!(HostRequest::parse(b"not json").is_err());
        assert!(HostRequest::parse(b"[]").is_err());
        assert!(parse(json!({"type": "ping"})).is_err());
    }

    #[test]
    fn only_http_and_https_urls_pass() {
        for url in [
            "file:///etc/passwd",
            "blob:https://example.com/x",
            "data:text/plain,hi",
            "ftp://example.com/x",
            "not a url",
            "",
        ] {
            assert!(
                parse(json!({"type": "add", "id": 1, "url": url})).is_err(),
                "{url}"
            );
        }
        assert!(parse(json!({"type": "add", "id": 1, "url": "http://example.com/x"})).is_ok());
    }

    #[test]
    fn a_refused_add_names_its_request() {
        let (id, message) = parse(json!({"type": "add", "id": 9, "url": "ftp://x/y"})).unwrap_err();
        assert_eq!(id, Some(9));
        assert!(message.contains("http"), "{message}");
    }

    #[test]
    fn url_and_filename_limits() {
        let long_url = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
        assert!(parse(json!({"type": "add", "id": 1, "url": long_url})).is_err());

        for name in ["", "a/b", "a\\b", "..", "a..b", "a\nb", &"n".repeat(256)] {
            let message =
                json!({"type": "add", "id": 1, "url": "https://example.com/x", "filename": name});
            assert!(parse(message).is_err(), "{name:?}");
        }
        let ok = json!({"type": "add", "id": 1, "url": "https://example.com/x",
            "filename": "n".repeat(255)});
        assert!(parse(ok).is_ok());
    }

    #[test]
    fn context_must_have_the_right_shape() {
        for context in [
            json!({"cookies": "x"}),
            json!({"referer": 1}),
            json!({"user_agent": []}),
        ] {
            let message = json!({"type": "add", "id": 1, "url": "https://example.com/x",
                "context": context});
            assert!(parse(message).is_err(), "{context}");
        }
        let not_an_object =
            json!({"type": "add", "id": 1, "url": "https://example.com/x", "context": 5});
        assert!(parse(not_an_object).is_err());
    }

    #[test]
    fn a_cookie_of_the_wrong_shape_is_refused_without_quoting_it() {
        for cookies in [
            json!([5]),
            json!([{"value": "secret-value", "domain": "example.com"}]),
            json!([{"name": "a", "value": "secret-value", "domain": "example.com",
                "expires": "secret-value"}]),
        ] {
            let message = json!({"type": "add", "id": 1, "url": "https://example.com/x",
                "context": {"cookies": cookies}});
            let (id, text) = parse(message).unwrap_err();
            assert_eq!(id, Some(1));
            assert!(!text.contains("secret-value"), "{text}");
        }
    }

    #[test]
    fn the_extensions_cookie_shape_parses_into_the_typed_context() {
        let message = json!({"type": "add", "id": 1, "url": "https://example.com/x",
            "context": {
                "cookies": [{"name": "sid", "value": "v", "domain": ".example.com", "path": "/a",
                    "secure": true, "host_only": false, "expires": 1893456000.5}],
                "referer": "https://example.com/page", "user_agent": "UA"}});
        let HostRequest::Add { context, .. } = parse(message).unwrap() else {
            panic!("an add");
        };
        let context = context.unwrap();
        assert_eq!(context.cookies.len(), 1);
        assert_eq!(context.cookies[0].expires, Some(1_893_456_000));
        assert!(context.cookies[0].secure);
        assert_eq!(context.referer.as_deref(), Some("https://example.com/page"));
        assert_eq!(context.user_agent.as_deref(), Some("UA"));
    }

    #[test]
    fn an_add_carries_the_size_the_browser_knows() {
        let size_of = |message: serde_json::Value| match parse(message).unwrap() {
            HostRequest::Add { size, .. } => size,
            _ => panic!("not an add"),
        };
        let add = |extra: serde_json::Value| {
            let mut m = json!({"type": "add", "id": 1, "url": "https://example.com/x"});
            m.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            m
        };
        assert_eq!(
            size_of(add(json!({"size": 6_442_450_944u64}))),
            Some(6_442_450_944)
        );
        assert_eq!(size_of(add(json!({"size": 0}))), None);
        assert_eq!(size_of(add(json!({}))), None);
        assert!(parse(add(json!({"size": "big"}))).is_err());
    }

    #[test]
    fn daemon_params_carry_the_context_and_no_other_settings() {
        let context = RequestContext {
            referer: Some("https://example.com/".to_string()),
            ..RequestContext::default()
        };
        let params = add_params(
            "https://example.com/x",
            Some("x.zip"),
            Some(&context),
            None,
            false,
        );
        assert_eq!(
            serde_json::to_value(params).unwrap(),
            json!({"url": "https://example.com/x", "filename": "x.zip",
                "context": {"referer": "https://example.com/"}, "added_by": "browser"})
        );
        let bare = add_params("https://example.com/x", None, None, None, false);
        assert_eq!(
            serde_json::to_value(bare).unwrap(),
            json!({"url": "https://example.com/x", "added_by": "browser"})
        );
    }

    #[test]
    fn replies_have_the_documented_shape() {
        let ok = HostReply::success(2, json!({"download_id": "dl_5", "filename": "x.zip"}));
        assert_eq!(
            serde_json::from_slice::<Value>(&ok.to_bytes()).unwrap(),
            json!({"id": 2, "ok": true, "result": {"download_id": "dl_5", "filename": "x.zip"}})
        );
        let err = HostReply::failure(Some(2), HostErrorKind::Duplicate, Some(-32005), "dup");
        assert_eq!(
            serde_json::from_slice::<Value>(&err.to_bytes()).unwrap(),
            json!({"id": 2, "ok": false,
                "error": {"kind": "duplicate", "code": -32005, "message": "dup"}})
        );
        let no_id = HostReply::failure(None, HostErrorKind::TooLarge, None, "big");
        let value = serde_json::from_slice::<Value>(&no_id.to_bytes()).unwrap();
        assert_eq!(value["id"], Value::Null);
        assert_eq!(value["error"]["kind"], "too_large");
        assert!(value["error"].get("code").is_none());
    }

    #[test]
    fn a_title_that_is_not_a_string_is_refused() {
        let (_, message) = parse(json!({
            "type": "add", "id": 9, "url": "https://example.com/x",
            "context": {"title": 5}
        }))
        .unwrap_err();
        assert!(message.contains("context.title"), "{message}");
    }

    #[test]
    fn a_title_reaches_the_daemon_context() {
        let request = parse(json!({
            "type": "add", "id": 9, "url": "https://example.com/x",
            "context": {"title": "Angel One"}
        }))
        .unwrap();
        let HostRequest::Add { context, .. } = request else {
            panic!("an add")
        };
        assert_eq!(context.unwrap().title.as_deref(), Some("Angel One"));
    }

    #[test]
    fn status_and_choose_quality_parse() {
        assert_eq!(
            parse(json!({"type": "status", "id": 3, "download_id": "dl_12"})).unwrap(),
            HostRequest::Status {
                id: 3,
                download_id: "dl_12".to_string()
            }
        );
        assert_eq!(
            parse(json!({"type": "choose_quality", "id": 4, "download_id": "dl_12", "choice_id": "1080-mp4"}))
                .unwrap(),
            HostRequest::ChooseQuality {
                id: 4,
                download_id: "dl_12".to_string(),
                choice_id: "1080-mp4".to_string()
            }
        );
        assert_eq!(
            parse(json!({"type": "status", "id": 3, "download_id": "dl_12"}))
                .unwrap()
                .id(),
            3
        );
    }

    #[test]
    fn bad_download_ids_are_invalid() {
        let long = "a".repeat(MAX_ID_BYTES + 1);
        for bad in ["", "dl 1", "../x", "dl_1\n", long.as_str()] {
            let (id, _) =
                parse(json!({"type": "status", "id": 5, "download_id": bad})).unwrap_err();
            assert_eq!(id, Some(5), "{bad:?}");
        }
        assert!(
            parse(json!({"type": "status", "id": 5, "download_id": "a".repeat(MAX_ID_BYTES)}))
                .is_ok()
        );
    }

    #[test]
    fn bad_choice_ids_are_invalid() {
        let long = "a".repeat(MAX_ID_BYTES + 1);
        for bad in ["", "a\nb", long.as_str()] {
            let request =
                json!({"type": "choose_quality", "id": 6, "download_id": "dl_1", "choice_id": bad});
            let (id, _) = parse(request).unwrap_err();
            assert_eq!(id, Some(6), "{bad:?}");
        }
    }

    #[test]
    fn extra_fields_on_the_new_requests_are_refused() {
        assert!(parse(
            json!({"type": "status", "id": 1, "download_id": "dl_1", "destination": "/tmp"})
        )
        .is_err());
        assert!(parse(json!({"type": "choose_quality", "id": 1, "download_id": "dl_1", "choice_id": "a", "filename": "x"})).is_err());
    }

    #[test]
    fn the_host_marks_its_adds_as_browser() {
        assert_eq!(
            add_params("https://e.com/x", None, None, None, false).added_by,
            Some(AddedBy::Browser)
        );
    }

    #[test]
    fn not_found_is_snake_case_on_the_wire() {
        assert_eq!(
            serde_json::to_value(HostErrorKind::NotFound).unwrap(),
            json!("not_found")
        );
    }

    #[test]
    fn a_look_up_is_parsed_with_its_context() {
        let request = parse(json!({
            "type": "look_up", "id": 4, "url": "https://example.com/watch?v=1",
            "context": {"referer": "https://example.com/", "title": "A video"},
        }))
        .unwrap();
        let HostRequest::LookUp { id, url, context } = request else {
            panic!("not a look_up: {request:?}");
        };
        assert_eq!(id, 4);
        assert_eq!(url, "https://example.com/watch?v=1");
        assert_eq!(context.unwrap().title.as_deref(), Some("A video"));
        let bad = parse(json!({"type": "look_up", "id": 5, "url": "ftp://example.com/x"}));
        assert_eq!(bad.unwrap_err().0, Some(5));
    }

    #[test]
    fn an_add_carries_choice_id_and_page() {
        let request = parse(json!({
            "type": "add", "id": 6, "url": "https://example.com/watch.html",
            "choice_id": "1080-mp4", "page": true,
        }))
        .unwrap();
        let HostRequest::Add {
            choice_id, page, ..
        } = &request
        else {
            panic!("not an add: {request:?}");
        };
        assert_eq!(choice_id.as_deref(), Some("1080-mp4"));
        assert!(*page);
        let params = add_params(
            "https://example.com/watch.html",
            None,
            None,
            Some("1080-mp4"),
            true,
        );
        assert_eq!(params.choice_id.as_deref(), Some("1080-mp4"));
        assert_eq!(params.page, Some(true));
    }

    #[test]
    fn a_choice_id_too_long_is_refused() {
        let long = "x".repeat(MAX_ID_BYTES + 1);
        let request = parse(json!({
            "type": "add", "id": 7, "url": "https://example.com/watch", "choice_id": long,
        }));
        assert_eq!(request.unwrap_err().0, Some(7));
    }
}
