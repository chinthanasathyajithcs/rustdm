//! rustdm's crab, as MCP clients get it with the server's name (`serverInfo.icons`):
//! the extension's PNGs, sent inline as `data:` URIs so no file or link is needed.

use rmcp::model::Icon;

const ICON_48: &[u8] = include_bytes!("../../extension/icons/icon48.png");
const ICON_128: &[u8] = include_bytes!("../../extension/icons/icon128.png");

/// The crab at 48 and 128 pixels.
pub fn icons() -> Vec<Icon> {
    [(ICON_48, "48x48"), (ICON_128, "128x128")]
        .into_iter()
        .map(|(png, size)| {
            let mut icon = Icon::new(format!("data:image/png;base64,{}", base64(png)));
            icon.mime_type = Some("image/png".to_string());
            icon.sizes = Some(vec![size.to_string()]);
            icon
        })
        .collect()
}

/// Standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"hello world"), "aGVsbG8gd29ybGQ=");
    }

    #[test]
    fn the_icons_are_pngs_at_two_sizes() {
        let icons = icons();
        assert_eq!(icons.len(), 2);
        assert!(icons[0]
            .src
            .starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert_eq!(
            icons[1].sizes.as_deref(),
            Some(&["128x128".to_string()][..])
        );
    }
}
