//! Waits for the internet: a download that loses it goes on by itself when it
//! is back, instead of using up its tries. The internet is looked for only
//! while a download has network trouble.

use super::core::DaemonCore;
use super::task::{TaskRecord, MAX_RETRY_DELAY};
use crate::home_network::local_host;
use crate::ipc::protocol::DownloadStatus;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How soon new network trouble is noticed: before the first retry.
const NOTICE_EVERY: Duration = Duration::from_secs(1);
/// How often to look while downloads wait for the internet.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// Answers when the internet is there. rustdm uses GitHub already, for its
/// updates; the connection is closed again and nothing is sent.
const ASKED: &str = "github.com:443";
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
const GONE: &str = "No internet connection; continues by itself when it's back";

/// What a download with network trouble knows about the internet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seen {
    #[default]
    NotAsked,
    There,
    Gone,
}

/// How the internet is looked for.
#[derive(Clone, Debug)]
pub enum Internet {
    Real,
    /// There while the switch is on, for every link.
    #[cfg(feature = "testing")]
    Pretend(Arc<std::sync::atomic::AtomicBool>),
}

impl Internet {
    async fn is_there(&self) -> bool {
        match self {
            Self::Real => {
                let answer = tokio::net::TcpStream::connect(ASKED);
                matches!(tokio::time::timeout(ANSWER_WITHIN, answer).await, Ok(Ok(_)))
            }
            #[cfg(feature = "testing")]
            Self::Pretend(there) => there.load(std::sync::atomic::Ordering::SeqCst),
        }
    }

    /// Whether `link` needs the internet: one on this computer or the home
    /// network does not.
    fn needed_for(&self, link: &str) -> bool {
        match self {
            Self::Real => url::Url::parse(link).is_ok_and(|url| local_host(&url).is_none()),
            #[cfg(feature = "testing")]
            Self::Pretend(_) => true,
        }
    }
}

impl TaskRecord {
    /// It has network trouble, and the internet may be why.
    fn asks_for_internet(&self, internet: &Internet) -> bool {
        self.status == DownloadStatus::Retrying
            && !self.running
            && self.internet != Seen::There
            && internet.needed_for(&self.url)
    }

    fn internet_is(&mut self, there: bool, now: Instant) {
        match (self.internet, there) {
            (Seen::Gone, true) => {
                self.retry_at = Some(now);
                self.error_message = None;
            }
            (Seen::NotAsked, false) => {
                // It had no fair try. One now and then goes on all the same:
                // the look may be wrong, such as behind a proxy.
                self.retries = 0;
                self.retry_at = Some(now + MAX_RETRY_DELAY);
                self.error_message = Some(GONE.to_string());
            }
            _ => {}
        }
        self.internet = if there { Seen::There } else { Seen::Gone };
    }
}

impl DaemonCore {
    /// Look for the internet in this way instead (for tests).
    pub fn with_internet(mut self, internet: Internet) -> Self {
        self.internet = internet;
        self
    }

    /// Look for the internet if a download has network trouble: those without
    /// it wait, and go on once it is back.
    pub async fn look_for_internet(&self) {
        if self.asking_for_internet().is_empty() {
            return;
        }
        let there = self.internet.is_there().await;
        let now = Instant::now();
        for task in self.asking_for_internet() {
            let mut task = task.lock().unwrap();
            // It may have been paused in the meantime.
            if task.asks_for_internet(&self.internet) {
                task.internet_is(there, now);
            }
        }
        self.retry_due_downloads();
    }

    fn asking_for_internet(&self) -> Vec<Arc<Mutex<TaskRecord>>> {
        let state = self.state.lock().unwrap();
        let asks = |t: &&Arc<Mutex<TaskRecord>>| {
            let task = t.lock().unwrap();
            task.asks_for_internet(&self.internet)
        };
        state.downloads.values().filter(asks).cloned().collect()
    }
}

/// Look for the internet whenever a download of `core` needs it, until this
/// task ends.
pub(super) async fn watch(core: DaemonCore) {
    let mut looked = Instant::now();
    loop {
        tokio::time::sleep(NOTICE_EVERY).await;
        let asking = core.asking_for_internet();
        let new_trouble = asking
            .iter()
            .any(|t| t.lock().unwrap().internet == Seen::NotAsked);
        if new_trouble || looked.elapsed() >= LOOK_EVERY {
            core.look_for_internet().await;
            looked = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_on_this_computer_and_the_home_network_need_no_internet() {
        let needed = |link| Internet::Real.needed_for(link);
        assert!(needed("https://example.com/a.zip"));
        assert!(needed("http://93.184.216.34/a.zip"));
        assert!(!needed("http://127.0.0.1:8080/a.zip"));
        assert!(!needed("http://192.168.1.10/a.zip"));
        assert!(!needed("http://nas.local/a.zip"));
    }
}
