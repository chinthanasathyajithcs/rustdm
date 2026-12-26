//! Waits for the internet: a download that loses it goes on by itself when it
//! is back, instead of using up its tries. The internet is looked for only
//! while a download has network trouble.

use super::core::DaemonCore;
use super::task::{TaskRecord, MAX_RETRY_DELAY};
use crate::home_network::local_host;
use crate::ipc::protocol::DownloadStatus;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;

/// How soon new network trouble is noticed: before the first retry.
const NOTICE_EVERY: Duration = Duration::from_secs(1);
/// How often to look while downloads wait for the internet.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// Answers when the internet is there. rustdm uses GitHub already, for its
/// updates; the connection is closed again and nothing is sent.
const ASKED: &str = "github.com:443";
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
/// How many of the downloads' own servers are asked when GitHub is silent.
const SERVERS_ASKED: usize = 3;
/// After this long without internet, waiting for it is no reason to keep the
/// computer awake.
const WAITS_AWAKE_FOR: Duration = Duration::from_secs(30 * 60);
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
    /// `links` are the downloads that have network trouble.
    async fn is_there(&self, links: &[String]) -> bool {
        match self {
            Self::Real => {
                let answer = tokio::net::TcpStream::connect(ASKED);
                matches!(tokio::time::timeout(ANSWER_WITHIN, answer).await, Ok(Ok(_)))
                    || anyone_answers(&asking_client(), servers_of(links)).await
            }
            #[cfg(feature = "testing")]
            Self::Pretend(there) => there.load(std::sync::atomic::Ordering::SeqCst),
        }
    }

    /// Whether `link` needs the internet: one on this computer or the home
    /// network does not.
    fn needed_for(&self, link: &str) -> bool {
        match self {
            Self::Real => Url::parse(link).is_ok_and(|url| local_host(&url).is_none()),
            #[cfg(feature = "testing")]
            Self::Pretend(_) => true,
        }
    }
}

/// Asks servers over the same proxy as the downloads, if the system has one.
fn asking_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(ANSWER_WITHIN)
        .build()
        .unwrap_or_default()
}

/// The front pages of the first few servers in `links`, and GitHub's: where
/// rustdm goes through a proxy, only that way reaches it.
fn servers_of(links: &[String]) -> Vec<Url> {
    let mut servers: Vec<Url> = Vec::new();
    for link in links {
        let Ok(front) = Url::parse(link).and_then(|url| url.join("/")) else {
            continue;
        };
        if servers.len() < SERVERS_ASKED && !servers.contains(&front) {
            servers.push(front);
        }
    }
    servers.extend(Url::parse(&format!("https://{ASKED}/")));
    servers
}

/// True as soon as one of `servers` answers, whatever it says.
async fn anyone_answers(client: &reqwest::Client, servers: Vec<Url>) -> bool {
    let mut asked = tokio::task::JoinSet::new();
    for server in servers {
        let request = client.head(server).send();
        asked.spawn(async move {
            match request.await {
                Ok(_) => true,
                // It was reached, and what it said made no sense.
                Err(e) => !e.is_connect() && !e.is_timeout(),
            }
        });
    }
    while let Some(answer) = asked.join_next().await {
        if answer.unwrap_or(false) {
            return true;
        }
    }
    false
}

impl TaskRecord {
    /// It has network trouble, and the internet may be why.
    fn asks_for_internet(&self, internet: &Internet) -> bool {
        self.status == DownloadStatus::Retrying
            && !self.running
            && self.internet != Seen::There
            && internet.needed_for(&self.url)
    }

    /// It has waited for the internet for so long that the computer may
    /// sleep. Data since then means the internet is back.
    pub(super) fn may_sleep_offline(&self, now: Instant) -> bool {
        matches!(
            self.status,
            DownloadStatus::Retrying | DownloadStatus::Active
        ) && self.downloaded_bytes <= self.bytes_at_start
            && self
                .offline_since
                .is_some_and(|since| now.saturating_duration_since(since) >= WAITS_AWAKE_FOR)
    }

    fn internet_is(&mut self, there: bool, now: Instant) {
        self.offline_since = match there {
            true => None,
            false => self.offline_since.or(Some(now)),
        };
        match (self.internet, there) {
            (Seen::Gone, true) => {
                self.retry_at = Some(now);
                self.error_message = None;
            }
            (Seen::NotAsked, false) => {
                // It had no fair try. One now and then goes on all the same:
                // the look may be wrong.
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
        let links: Vec<String> = self
            .asking_for_internet()
            .iter()
            .map(|t| t.lock().unwrap().url.clone())
            .collect();
        if links.is_empty() {
            return;
        }
        let there = self.internet.is_there(&links).await;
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

    #[test]
    fn each_server_is_asked_once_and_never_for_the_file_itself() {
        let links = [
            "https://a.example/one.zip?token=secret",
            "https://a.example/two.zip",
            "https://b.example:8443/x/three.zip",
            "not a link",
        ]
        .map(String::from);
        let servers: Vec<String> = servers_of(&links).iter().map(Url::to_string).collect();
        assert_eq!(
            servers,
            [
                "https://a.example/",
                "https://b.example:8443/",
                "https://github.com/"
            ]
        );
    }

    /// A server that gives everyone the same answer; its address.
    async fn says(answer: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 2048]).await;
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        address
    }

    fn client() -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
    }

    #[tokio::test]
    async fn a_server_that_answers_with_an_error_shows_that_the_internet_is_there() {
        let busy = says("HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n").await;
        let closed = "http://127.0.0.1:1/";
        let client = client().build().unwrap();
        let ask = |links: &[&str]| {
            let servers = links.iter().map(|l| Url::parse(l).unwrap()).collect();
            anyone_answers(&client, servers)
        };
        assert!(ask(&[closed, &busy]).await);
        assert!(!ask(&[closed]).await);
        assert!(!ask(&[]).await);
    }

    #[tokio::test]
    async fn an_answer_through_a_proxy_counts() {
        let proxy = says("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
        let client = client()
            .proxy(reqwest::Proxy::all(&proxy).unwrap())
            .build()
            .unwrap();
        let far_away = Url::parse("http://no-such-host.invalid/").unwrap();
        assert!(anyone_answers(&client, vec![far_away]).await);
    }
}
