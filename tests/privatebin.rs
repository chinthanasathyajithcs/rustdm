//! A PrivateBin paste of part links, made here the way PrivateBin makes one
//! (PBKDF2 key from the base58 key after `#`, AES-256-GCM with a 16-byte
//! nonce, raw deflate), served by a local server, read by find_files.

use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::aes::Aes256;
use aes_gcm::AesGcm;
use base64::Engine;
use rustdm::engine::build_client;
use rustdm::find::find_files;
use rustdm::testing::{pattern_bytes, Route, TestServer};
use serde_json::{json, Value};
use std::io::Write;
use std::num::NonZeroU32;

const PASTE_ID: &str = "5e71ac5bf424ed61";
const BASE58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

fn base58(bytes: &[u8]) -> String {
    let mut digits: Vec<u8> = Vec::new();
    for &byte in bytes {
        let mut carry = u32::from(byte);
        for digit in digits.iter_mut() {
            carry += u32::from(*digit) << 8;
            *digit = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    std::iter::repeat_n('1', zeros)
        .chain(digits.iter().rev().map(|&d| BASE58[d as usize] as char))
        .collect()
}

/// The JSON PrivateBin answers for a paste of `text`, locked with `key`.
fn paste_json(text: &str, key: &[u8; 32], burn: bool) -> Value {
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let iv = [7u8; 16];
    let salt = [9u8; 8];
    let adata = json!([
        [b64(&iv), b64(&salt), 100000, 256, 128, "aes", "gcm", "zlib"],
        "markdown",
        0,
        u8::from(burn)
    ]);
    let mut derived = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(100000).unwrap(),
        &salt,
        key,
        &mut derived,
    );
    let message = serde_json::to_vec(&json!({ "paste": text })).unwrap();
    let mut packer = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    packer.write_all(&message).unwrap();
    let packed = packer.finish().unwrap();
    let cipher = AesGcm::<Aes256, U16>::new_from_slice(&derived).unwrap();
    let aad = serde_json::to_vec(&adata).unwrap();
    let ct = cipher
        .encrypt(
            aes_gcm::Nonce::<U16>::from_slice(&iv),
            Payload {
                msg: &packed,
                aad: &aad,
            },
        )
        .unwrap();
    json!({ "status": 0, "id": PASTE_ID, "v": 2, "adata": adata, "ct": b64(&ct), "meta": {} })
}

async fn paste_site(text_for: impl Fn(&str) -> String, key: &[u8; 32], burn: bool) -> TestServer {
    let server = TestServer::start_routes(vec![
        (
            "/f/game.part01.rar".to_string(),
            Route::ok(pattern_bytes(100)),
        ),
        (
            "/f/game.part02.rar".to_string(),
            Route::ok(pattern_bytes(100)),
        ),
    ])
    .await;
    let text = text_for(server.url().as_str().trim_end_matches('/'));
    let json = paste_json(&text, key, burn).to_string();
    server.set_route(
        &format!("/?{PASTE_ID}"),
        Route::ok(json.into_bytes()).with_header("Content-Type", "application/json"),
    );
    server
}

fn parts_text(base: &str) -> String {
    format!("##Download links\n- {base}/f/game.part01.rar\n- {base}/f/game.part02.rar\n")
}

#[tokio::test]
async fn a_paste_of_parts_is_opened_with_the_key_in_its_link() {
    let key = [42u8; 32];
    let server = paste_site(parts_text, &key, false).await;
    let link = format!("{}?{PASTE_ID}#{}", server.url(), base58(&key));
    let found = find_files(&build_client(), &url::Url::parse(&link).unwrap())
        .await
        .unwrap();

    assert_eq!(found.sets.len(), 1, "{found:?}");
    assert_eq!(found.sets[0].name, "game.part*.rar");
    assert_eq!(found.sets[0].files.len(), 2);
    assert!(found.sets[0].missing.is_empty());
    assert_eq!(found.title.as_deref(), Some("Paste on 127.0.0.1"));
}

#[tokio::test]
async fn a_paste_that_deletes_itself_says_this_was_its_only_read() {
    let key = [5u8; 32];
    let server = paste_site(parts_text, &key, true).await;
    let link = format!("{}?{PASTE_ID}#{}", server.url(), base58(&key));
    let found = find_files(&build_client(), &url::Url::parse(&link).unwrap())
        .await
        .unwrap();
    assert!(
        found.title.unwrap().contains("only read"),
        "the user is told"
    );
}

#[tokio::test]
async fn a_key_that_does_not_fit_says_so() {
    let server = paste_site(parts_text, &[1u8; 32], false).await;
    let link = format!("{}?{PASTE_ID}#{}", server.url(), base58(&[2u8; 32]));
    let error = find_files(&build_client(), &url::Url::parse(&link).unwrap())
        .await
        .unwrap_err();
    assert!(error.contains("password"), "{error}");
}

#[tokio::test]
async fn a_link_shaped_like_a_paste_on_an_ordinary_site_is_read_as_a_page() {
    let server = TestServer::start_routes(vec![(
        format!("/?{PASTE_ID}"),
        Route::ok(br#"<html><a href="/f/a.zip">a.zip</a></html>"#.to_vec())
            .with_header("Content-Type", "text/html"),
    )])
    .await;
    server.set_route("/f/a.zip", Route::ok(pattern_bytes(10)));
    let link = format!("{}?{PASTE_ID}#{}", server.url(), base58(&[3u8; 32]));
    let found = find_files(&build_client(), &url::Url::parse(&link).unwrap())
        .await
        .unwrap();
    assert_eq!(found.files.len(), 1, "{found:?}");
}
