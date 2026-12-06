//! The brand icon files: one steel tile drawing, packed for Windows.

use std::fs;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const OLD_CRAB_COLOURS: [&str; 3] = ["#f2742c", "#d65a17", "#ffd27a"];

fn read(path: &str) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

#[test]
fn ico_has_the_ten_png_sizes() {
    let ico = read("assets/icon/rustdm.ico");
    assert_eq!(&ico[0..4], &[0, 0, 1, 0], "ICONDIR type 1");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut sizes = Vec::new();
    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let width = if entry[0] == 0 {
            256
        } else {
            u32::from(entry[0])
        };
        let height = if entry[1] == 0 {
            256
        } else {
            u32::from(entry[1])
        };
        assert_eq!(width, height, "entry {i} is square");
        let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        assert!(offset + len <= ico.len(), "entry {i} fits in the file");
        assert_eq!(
            &ico[offset..offset + 8],
            &PNG_SIGNATURE,
            "entry {i} is a PNG"
        );
        sizes.push(width);
    }
    assert_eq!(sizes, [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]);
}

#[test]
fn svgs_are_the_metal_tile() {
    for path in ["assets/icon/rustdm.svg", "assets/icon/rustdm-small.svg"] {
        let svg = String::from_utf8(read(path)).unwrap().to_lowercase();
        assert!(svg.contains("id=\"gun\""), "{path} has the gunmetal tile");
        assert!(svg.contains("id=\"chrome\""), "{path} has the chrome rim");
        for old in OLD_CRAB_COLOURS {
            assert!(
                !svg.contains(old),
                "{path} still has the old crab colour {old}"
            );
        }
    }
}
