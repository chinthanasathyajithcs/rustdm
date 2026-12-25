//! "Check connection": whether a browser's extension can reach this rustdm.
//! It looks at what the browser was told and starts the browser link the way
//! the browser does; when the extension was last heard is the dashboard's.

use super::{connect, Browser};
use crate::nmhost::install::{self, BrowserEntry};
use crate::nmhost::origin::STORE_EXTENSION_ID;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The browser link answers within milliseconds; the dashboard waits for it.
const ANSWER_LIMIT: Duration = Duration::from_secs(3);
/// A ping's answer is a few hundred bytes.
const ANSWER_CAP_BYTES: usize = 64 * 1024;

/// One thing that was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub ok: bool,
    pub text: String,
    /// What to do about it.
    pub advice: Option<String>,
}

impl Finding {
    fn good(text: String) -> Self {
        Self {
            ok: true,
            text,
            advice: None,
        }
    }

    fn bad(text: String, advice: &str) -> Self {
        Self {
            ok: false,
            text,
            advice: Some(advice.to_string()),
        }
    }
}

/// Check `browser`, repairing what it was told about rustdm when that is off.
pub fn check(browser: Browser) -> Vec<Finding> {
    let exe = match install::host_exe_path() {
        Ok(exe) => exe,
        Err(e) => {
            let text = format!("rdm can't find itself: {e}");
            return vec![Finding::bad(text, "Install rustdm again.")];
        }
    };
    vec![
        told(browser, &exe),
        link(ask(&exe, STORE_EXTENSION_ID, ANSWER_LIMIT)),
    ]
}

/// The name `browser` is registered under. On Windows the smaller ones read
/// Chrome's entry.
fn entry_name(browser: Browser) -> &'static str {
    match browser {
        Browser::Edge => "Microsoft Edge",
        Browser::Chrome => "Google Chrome",
        _ if cfg!(windows) => "Google Chrome",
        other => other.name(),
    }
}

/// Whether `browser` is registered with the rdm at `exe`.
fn knows(entries: &[BrowserEntry], browser: Browser, exe: &Path) -> bool {
    entries.iter().any(|entry| {
        entry.browser == entry_name(browser)
            && entry.registered
            && entry.host_path.as_deref() == Some(exe)
    })
}

fn told(browser: Browser, exe: &Path) -> Finding {
    let name = browser.name();
    let good = Finding::good(format!("{name} knows where rustdm is"));
    let now_knows = || install::status().is_ok_and(|entries| knows(&entries, browser, exe));
    if connect::known_from_package(browser, exe) || now_knows() {
        return good;
    }
    match connect::register(browser) {
        Ok(()) if now_knows() => {
            Finding::good(format!("{name} didn't know where rustdm is. Repaired."))
        }
        Ok(()) => Finding::bad(
            format!("{name} doesn't know where rustdm is"),
            "Open the browser once, then check again.",
        ),
        Err(e) => Finding::bad(e, "Install rustdm again."),
    }
}

/// What the browser link's answer to a ping means.
fn link(answer: io::Result<Value>) -> Finding {
    match answer {
        Ok(reply) if reply["ok"] != true => Finding::bad(
            "rustdm's browser link answered with an error".to_string(),
            "Install rustdm again.",
        ),
        Ok(reply) if reply["result"]["daemon"]["running"] == true => {
            Finding::good("rustdm answers the browser".to_string())
        }
        Ok(_) => Finding::bad(
            "rustdm's background part is not running".to_string(),
            "Close rustdm and open it again.",
        ),
        Err(e) => Finding::bad(
            format!("rustdm's browser link doesn't answer: {e}"),
            "Install rustdm again.",
        ),
    }
}

/// Start `exe` as the browser link of `extension`, as a browser does, and ask
/// whether it is there.
pub fn ask(exe: &Path, extension: &str, limit: Duration) -> io::Result<Value> {
    let mut child = Command::new(exe)
        .arg(format!("chrome-extension://{extension}/"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (tell, told) = mpsc::channel();
    if let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) {
        std::thread::spawn(move || {
            let _ = tell.send(converse(input, output));
        });
    }
    let answer = told
        .recv_timeout(limit)
        .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time")));
    // It ends by itself when its input closes; this is for one that hangs.
    let _ = child.kill();
    let _ = child.wait();
    answer
}

/// One message each way: its length in four bytes, then JSON.
fn converse(mut input: impl Write, mut output: impl Read) -> io::Result<Value> {
    let ping = serde_json::to_vec(&json!({ "type": "ping", "id": 1 }))?;
    input.write_all(&(ping.len() as u32).to_ne_bytes())?;
    input.write_all(&ping)?;
    input.flush()?;
    let mut length = [0u8; 4];
    output.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > ANSWER_CAP_BYTES {
        return Err(io::Error::other("the answer is too long"));
    }
    let mut body = vec![0u8; length];
    output.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(browser: &'static str, registered: bool, host: Option<&str>) -> BrowserEntry {
        BrowserEntry {
            browser,
            location: String::new(),
            registered,
            host_path: host.map(PathBuf::from),
        }
    }

    #[test]
    fn a_browser_knows_rustdm_only_when_it_points_at_this_one() {
        let exe = Path::new("/apps/rdm");
        let knows_with = |entry| knows(&[entry], Browser::Chrome, exe);
        assert!(knows_with(entry("Google Chrome", true, Some("/apps/rdm"))));
        assert!(!knows_with(entry("Google Chrome", true, Some("/old/rdm"))));
        assert!(!knows_with(entry("Google Chrome", true, None)));
        assert!(!knows_with(entry("Google Chrome", false, None)));
        assert!(!knows_with(entry(
            "Microsoft Edge",
            true,
            Some("/apps/rdm")
        )));
    }

    #[test]
    fn each_answer_says_what_to_do() {
        let ping = |ok: bool, running: bool| {
            link(Ok(
                json!({ "ok": ok, "result": { "daemon": { "running": running } } }),
            ))
        };
        assert!(ping(true, true).ok);
        let stopped = ping(true, false);
        assert!(!stopped.ok && stopped.advice.is_some(), "{stopped:?}");
        assert!(!ping(false, true).ok);
        let silent = link(Err(io::Error::other("no answer in time")));
        assert!(silent.text.contains("no answer in time"), "{silent:?}");
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error() {
        let gone = Path::new("/no/such/rdm");
        assert!(ask(gone, STORE_EXTENSION_ID, ANSWER_LIMIT).is_err());
    }

    #[test]
    fn an_answer_is_read_and_a_huge_one_refused() {
        let body = br#"{"id":1,"ok":true}"#;
        let mut wire = (body.len() as u32).to_ne_bytes().to_vec();
        wire.extend_from_slice(body);
        let mut sent = Vec::new();
        assert_eq!(converse(&mut sent, &wire[..]).unwrap()["ok"], true);
        assert!(sent.ends_with(b"}") && sent.len() > 4);
        let huge = u32::MAX.to_ne_bytes();
        assert!(converse(Vec::new(), &huge[..]).is_err());
    }
}
