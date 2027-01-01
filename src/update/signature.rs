//! The signed checksum list every release carries: `SHA256SUMS` names each
//! file with its SHA-256, and `SHA256SUMS.sig` is its Ed25519 signature, made
//! with a key that is never on GitHub (`packaging/release/sign.mjs`). An update
//! is installed only if it matches, so a file that someone else put into a
//! release is refused.
//!
//! The files' names hold their version, so an old signed list can't pass for a
//! newer release.

use crate::tools::checksum::{parse_strict_sums, unique_hash};
use ring::signature::{UnparsedPublicKey, ED25519};

pub const SUMS_FILE: &str = "SHA256SUMS";
pub const SIGNATURE_FILE: &str = "SHA256SUMS.sig";

const KEY_BYTES: usize = 32;
pub type PublicKey = [u8; KEY_BYTES];

/// The keys rustdm accepts, one in each line as hex. A second one can be added
/// before the first is retired.
const RELEASE_KEYS: &str = include_str!("../../packaging/release/signing-key.pub");

pub fn release_keys() -> Vec<PublicKey> {
    RELEASE_KEYS.lines().filter_map(parse_key).collect()
}

pub fn parse_key(hex: &str) -> Option<PublicKey> {
    let hex = hex.trim();
    if hex.len() != 2 * KEY_BYTES || !hex.is_ascii() {
        return None;
    }
    let mut key = [0; KEY_BYTES];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

/// The SHA-256 that `sums` gives for `file`, if one of `keys` signed `sums`.
pub fn signed_hash(
    sums: &[u8],
    signature: &[u8],
    keys: &[PublicKey],
    file: &str,
) -> Result<String, String> {
    let is_ours = keys.iter().any(|key| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(sums, signature)
            .is_ok()
    });
    if !is_ours {
        return Err("the update isn't signed by rustdm, so it was not installed".to_string());
    }
    std::str::from_utf8(sums)
        .ok()
        .and_then(parse_strict_sums)
        .and_then(|lines| unique_hash(&lines, file))
        .ok_or_else(|| format!("the release's checksum list doesn't name {file}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list signed by Node, as `sign.mjs` does, with a key made for this test.
    const KEY: &str = "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c";
    const SIGNATURE: &str = "f8b8a81b81b19589267b69a350deaa30af46cf04ddc17eb7debc9ae9daf890aa\
                             9f78624d97a73c337e0097f3ae3dd6d3b111d2556738452eea7b28033b062102";
    const SETUP: &str = "rustdm-setup-0.2.0.exe";

    fn sums() -> String {
        format!(
            "{}  {SETUP}\n{}  rustdm_0.2.0_amd64.deb\n",
            "11".repeat(32),
            "22".repeat(32)
        )
    }

    fn signature() -> Vec<u8> {
        (0..SIGNATURE.len() / 2)
            .map(|i| u8::from_str_radix(&SIGNATURE[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn a_list_signed_by_the_release_script_gives_the_files_hash() {
        let keys = [parse_key(KEY).unwrap()];
        let hash = |file| signed_hash(sums().as_bytes(), &signature(), &keys, file);
        assert_eq!(hash(SETUP), Ok("11".repeat(32)));
        assert!(hash("rustdm-setup-0.3.0.exe")
            .unwrap_err()
            .contains("0.3.0"));
    }

    #[test]
    fn a_changed_list_or_another_key_is_refused() {
        let keys = [parse_key(KEY).unwrap()];
        let changed = sums().replace("11", "33");
        let refused = |sums: &str, signature: &[u8], keys: &[PublicKey]| {
            let answer = signed_hash(sums.as_bytes(), signature, keys, SETUP);
            assert!(answer.unwrap_err().contains("isn't signed by rustdm"));
        };
        refused(&changed, &signature(), &keys);
        refused(&sums(), &[0; 64], &keys);
        refused(&sums(), b"", &keys);
        refused(&sums(), &signature(), &release_keys());
        refused(&sums(), &signature(), &[]);
    }

    #[test]
    fn rustdm_has_a_release_key() {
        assert_eq!(release_keys().len(), RELEASE_KEYS.lines().count());
        assert!(!release_keys().is_empty());
        for odd in ["", "12", &"zz".repeat(32), &"é".repeat(32)] {
            assert_eq!(parse_key(odd), None, "{odd}");
        }
    }
}
