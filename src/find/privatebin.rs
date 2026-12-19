//! Pastes on PrivateBin, the open-source paste program many sites run (a
//! game repacker's paste site among them). A paste is stored encrypted; the
//! key is the part of the link after `#`, which a browser never sends to the
//! server. rustdm reads it as the browser does: it asks for the paste as
//! JSON, derives the key (PBKDF2-HMAC-SHA256), decrypts (AES-256-GCM), unpacks
//! (raw deflate) and takes the links from the text. Format 2 only, the one
//! PrivateBin has written since 2019. A paste with a password, or with a key
//! that doesn't fit, is left to the browser.

use super::links::{SeenLink, SeenPage};
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::aes::Aes256;
use aes_gcm::AesGcm;
use base64::Engine;
use serde_json::Value;
use std::io::Read;
use std::num::NonZeroU32;
use url::Url;

/// A paste and its JSON are far smaller than this.
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
/// Longest unpacked text read.
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// PrivateBin uses 100 000; far more is no paste worth the time.
const MAX_ITERATIONS: u64 = 2_000_000;
/// The key after `#` is 32 random bytes, written in base58.
const KEY_BYTES: usize = 32;
const BASE58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

type Aes256Gcm16 = AesGcm<Aes256, U16>;

/// Why a paste link gave no text.
#[derive(Debug, PartialEq, Eq)]
pub enum PasteError {
    /// The site is not PrivateBin: read the link as a page.
    NotAPaste,
    /// A PrivateBin paste that could not be opened, said in words.
    Failed(String),
}

/// An opened paste.
#[derive(Debug, PartialEq, Eq)]
pub struct Paste {
    pub text: String,
    /// The paste was set to be deleted once read: this read was its only one.
    pub burn_after_reading: bool,
}

/// Whether `url` looks like a PrivateBin paste link: a paste id after `?`
/// and a base58 key after `#` (PrivateBin may put a `-` before it).
pub fn is_paste_link(url: &Url) -> bool {
    let has_id = url.query().is_some_and(|q| !q.is_empty());
    has_id && url.fragment().and_then(key_of).is_some()
}

/// Ask for the paste at `url` and open it with the key in its `#`.
pub async fn read_paste(client: &reqwest::Client, url: &Url) -> Result<Paste, PasteError> {
    let key = url
        .fragment()
        .and_then(key_of)
        .ok_or(PasteError::NotAPaste)?;
    let mut ask = url.clone();
    ask.set_fragment(None);
    let response = client
        .get(ask)
        .header("X-Requested-With", "JSONHttpRequest")
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| PasteError::Failed(format!("couldn't reach the paste: {e}")))?;
    if !response.status().is_success() {
        return Err(PasteError::NotAPaste);
    }
    let body = read_capped(response).await?;
    let paste: Value = serde_json::from_slice(&body).map_err(|_| PasteError::NotAPaste)?;
    open_paste(&paste, &key)
}

/// Open the paste JSON with `key`.
pub fn open_paste(paste: &Value, key: &[u8]) -> Result<Paste, PasteError> {
    if paste
        .get("status")
        .and_then(Value::as_i64)
        .is_some_and(|s| s != 0)
    {
        let why = paste
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("it may have expired");
        return Err(PasteError::Failed(format!("the paste site says: {why}")));
    }
    let (Some(adata), Some(ct)) = (paste.get("adata"), paste.get("ct").and_then(Value::as_str))
    else {
        return Err(PasteError::NotAPaste);
    };
    if paste.get("v").and_then(Value::as_i64) != Some(2) {
        return Err(failed(
            "it uses an old PrivateBin format rustdm doesn't read",
        ));
    }
    let spec = Spec::of(adata).ok_or_else(|| failed("its settings aren't ones rustdm knows"))?;
    let mut derived = [0u8; KEY_BYTES];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        spec.iterations,
        &spec.salt,
        key,
        &mut derived,
    );
    let cipher = Aes256Gcm16::new_from_slice(&derived).map_err(|_| failed("bad key size"))?;
    let aad = serde_json::to_vec(adata).map_err(|_| failed("bad settings"))?;
    let ct = base64_decode(ct)?;
    let plain = cipher
        .decrypt(aes_gcm::Nonce::<U16>::from_slice(&spec.iv), Payload { msg: &ct, aad: &aad })
        .map_err(|_| failed("the key in the link doesn't fit; it may need a password, so open it in your browser"))?;
    let plain = if spec.zlib { inflate(&plain)? } else { plain };
    let message: Value =
        serde_json::from_slice(&plain).map_err(|_| failed("its text isn't readable"))?;
    let text = message
        .get("paste")
        .and_then(Value::as_str)
        .ok_or_else(|| failed("it holds no text"))?
        .to_string();
    Ok(Paste {
        text,
        burn_after_reading: adata.get(3).and_then(Value::as_i64) == Some(1),
    })
}

/// The links written in a paste's text, as a page the browser would show:
/// every http or https link, its end trimmed of the punctuation around it.
pub fn paste_page(page: &Url, paste: &Paste) -> SeenPage {
    let links = links_in_text(&paste.text)
        .into_iter()
        .map(|url| SeenLink {
            text: url.clone(),
            url,
            menu: false,
            hidden: false,
        })
        .collect();
    let host = page.host_str().unwrap_or("a paste site");
    SeenPage {
        title: Some(format!("Paste on {host}")),
        links,
    }
}

/// Every http or https link in `text`.
pub fn links_in_text(text: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut rest = text;
    while let Some(at) = find_link_start(rest) {
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
            .unwrap_or(tail.len());
        let link = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '*']);
        if link.len() > "https://".len() {
            links.push(link.to_string());
        }
        rest = &tail[end.max(1)..];
    }
    links
}

fn find_link_start(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    match (lower.find("https://"), lower.find("http://")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// What a paste's first settings say: how its key is made and how it is packed.
struct Spec {
    iv: Vec<u8>,
    salt: Vec<u8>,
    iterations: NonZeroU32,
    zlib: bool,
}

impl Spec {
    /// From `adata[0]`: [iv, salt, iterations, key bits, tag bits, "aes",
    /// "gcm", "zlib" or "none"].
    fn of(adata: &Value) -> Option<Self> {
        let spec = adata.get(0)?.as_array()?;
        let text = |i: usize| spec.get(i).and_then(Value::as_str);
        let number = |i: usize| spec.get(i).and_then(Value::as_u64);
        let iv = base64_decode(text(0)?).ok()?;
        let salt = base64_decode(text(1)?).ok()?;
        let iterations = number(2).filter(|n| *n <= MAX_ITERATIONS)?;
        let fits = iv.len() == 16
            && number(3) == Some(256)
            && number(4) == Some(128)
            && text(5) == Some("aes")
            && text(6) == Some("gcm");
        let zlib = match text(7)? {
            "zlib" => true,
            "none" => false,
            _ => return None,
        };
        fits.then_some(Self {
            iv,
            salt,
            iterations: NonZeroU32::new(u32::try_from(iterations).ok()?)?,
            zlib,
        })
    }
}

/// The key bytes of a link's `#`: base58, left-padded to 32 bytes as
/// PrivateBin does.
fn key_of(fragment: &str) -> Option<Vec<u8>> {
    let text = fragment.strip_prefix('-').unwrap_or(fragment);
    let bytes = base58_decode(text)?;
    if bytes.is_empty() || bytes.len() > KEY_BYTES {
        return None;
    }
    let mut key = vec![0u8; KEY_BYTES - bytes.len()];
    key.extend(bytes);
    Some(key)
}

/// Bitcoin-alphabet base58, as PrivateBin writes keys.
fn base58_decode(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() > 64 {
        return None;
    }
    let mut number: Vec<u8> = Vec::new(); // big-endian bytes
    for c in text.bytes() {
        let mut carry = BASE58.iter().position(|&b| b == c)? as u32;
        for byte in number.iter_mut().rev() {
            carry += u32::from(*byte) * 58;
            *byte = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            number.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let zeros = text.bytes().take_while(|&c| c == b'1').count();
    let mut bytes = vec![0u8; zeros];
    bytes.extend(number);
    Some(bytes)
}

fn base64_decode(text: &str) -> Result<Vec<u8>, PasteError> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| failed("its data isn't readable"))
}

fn inflate(packed: &[u8]) -> Result<Vec<u8>, PasteError> {
    let mut text = Vec::new();
    flate2::read::DeflateDecoder::new(packed)
        .take(MAX_TEXT_BYTES as u64 + 1)
        .read_to_end(&mut text)
        .map_err(|_| failed("its text couldn't be unpacked"))?;
    if text.len() > MAX_TEXT_BYTES {
        return Err(failed("its text is too long"));
    }
    Ok(text)
}

async fn read_capped(mut response: reqwest::Response) -> Result<Vec<u8>, PasteError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| PasteError::Failed(format!("the paste stopped part-way: {e}")))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_JSON_BYTES {
            return Err(PasteError::NotAPaste);
        }
    }
    Ok(body)
}

fn failed(why: &str) -> PasteError {
    PasteError::Failed(format!("couldn't open the paste: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base58_reads_bitcoin_style_keys() {
        assert_eq!(base58_decode("1"), Some(vec![0]));
        assert_eq!(base58_decode("2g"), Some(vec![0x61]));
        assert_eq!(base58_decode("11z"), Some(vec![0, 0, 57]));
        assert_eq!(base58_decode("0OIl"), None, "not in the alphabet");
        let key = key_of("4BFFDy4gguNsgepQkAqAgisQqJ2cBZcDUzQ8zWHqCwgF").unwrap();
        assert_eq!(key.len(), KEY_BYTES);
        assert_eq!(
            key_of("-4BFFDy4gguNsgepQkAqAgisQqJ2cBZcDUzQ8zWHqCwgF"),
            Some(key)
        );
    }

    #[test]
    fn a_paste_link_has_an_id_and_a_key() {
        let url = |s: &str| Url::parse(s).unwrap();
        assert!(is_paste_link(&url(
            "https://paste.example/?5e71ac5bf424ed61#4BFFDy4gguNsgepQkAqAgisQqJ2cBZcDUzQ8zWHqCwgF"
        )));
        assert!(
            !is_paste_link(&url("https://paste.example/#4BFFDy4ggu")),
            "no id"
        );
        assert!(!is_paste_link(&url("https://paste.example/?a=1")), "no key");
        assert!(
            !is_paste_link(&url("https://blog.example/?p=1#comments-0")),
            "not base58"
        );
    }

    #[test]
    fn links_are_taken_from_text_and_markdown() {
        let text = "##Download links\n- https://h.example/a#Game.part01.rar\n\
            - [Mirror](https://m.example/b.zip). See (http://x.example/c), \"https://q.example/d\"\n\
            no link: https:// alone";
        assert_eq!(
            links_in_text(text),
            [
                "https://h.example/a#Game.part01.rar",
                "https://m.example/b.zip",
                "http://x.example/c",
                "https://q.example/d"
            ]
        );
    }
}
