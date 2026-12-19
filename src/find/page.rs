//! Reading a download page: its HTML, up to a limit, trying again when the
//! site is busy. A page only a real browser gets is not forced: the error
//! says how the user shows it to rustdm.

use super::{judge, CHECK_TIMEOUT};
use crate::error::Error;
use crate::home_network::home_redirect;
use crate::probe::is_browser_check;
use crate::retry::{backoff_delay, retry_after_secs};
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE, RETRY_AFTER};
use reqwest::{Response, StatusCode};
use std::time::Duration;
use tokio::time::Instant;
use url::Url;

/// A download page is far smaller than this; more is not a page worth reading.
pub const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
/// How the user shows rustdm a page it can't read; ends such errors. Fits on
/// one line of the Add dialog.
pub const BROWSER_STEPS: &str = "In your browser: rustdm button > Find files on this page";
/// Times a busy or unreachable page is asked for.
const ATTEMPTS: u32 = 3;

/// The page's HTML, read up to `MAX_PAGE_BYTES`.
pub(super) async fn fetch_page(client: &reqwest::Client, page: &Url) -> Result<String, String> {
    let mut response = ask(client, page).await?;
    let status = response.status();
    if is_browser_check(response.headers()) {
        return Err(format!(
            "the site checks for a real browser first. {BROWSER_STEPS}"
        ));
    }
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(format!(
            "the page answered {}. {BROWSER_STEPS}",
            status.as_u16()
        ));
    }
    if is_busy(status) {
        return Err(format!(
            "the site is busy ({}); try again in a while",
            status.as_u16()
        ));
    }
    if !status.is_success() {
        return Err(format!("the page answered {}", status.as_u16()));
    }
    if is_a_file(&response, page) {
        return Err("this link is a file, not a page: download it as it is".to_string());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("the page stopped part-way: {e}"))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_PAGE_BYTES {
            return Err("the page is too big to read".to_string());
        }
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// The page's answer. A busy or unreachable site is asked again, as late as
/// it wants (`Retry-After`) but within `CHECK_TIMEOUT` in all; then its last
/// answer counts.
async fn ask(client: &reqwest::Client, page: &Url) -> Result<Response, String> {
    let give_up = Instant::now() + CHECK_TIMEOUT;
    let mut attempt = 1;
    loop {
        let answer = client.get(page.clone()).send().await;
        let wait = match &answer {
            Ok(r) if is_browser_check(r.headers()) || !is_busy(r.status()) => None,
            Ok(r) => Some(asked_wait(r).unwrap_or_else(|| backoff_delay(attempt, fastrand::f64()))),
            Err(e) if e.is_connect() || e.is_timeout() => {
                Some(backoff_delay(attempt, fastrand::f64()))
            }
            Err(_) => None,
        };
        match wait {
            Some(wait) if attempt < ATTEMPTS && Instant::now() + wait < give_up => {
                tokio::time::sleep(wait).await;
                attempt += 1;
            }
            _ => {
                return answer.map_err(|e| match home_redirect(&e) {
                    Some(host) => Error::HomeRedirect { host }.to_string(),
                    None => format!("couldn't reach the page: {e}"),
                })
            }
        }
    }
}

fn is_busy(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
    )
}

fn asked_wait(response: &Response) -> Option<Duration> {
    let value = response.headers().get(RETRY_AFTER)?;
    retry_after_secs(value.to_str().ok()?)
}

/// True when the answer is a file rather than a page: a type other than
/// HTML, an attachment, or (with no type at all) a link named like a file.
fn is_a_file(response: &Response, page: &Url) -> bool {
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let content_type = header(CONTENT_TYPE);
    if header(CONTENT_DISPOSITION).starts_with("attachment") {
        return true;
    }
    if content_type.is_empty() {
        return judge::file_ending(page).is_some();
    }
    !content_type.contains("html")
}
