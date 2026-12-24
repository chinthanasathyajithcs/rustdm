//! The extension in the Chrome Web Store: its page, and on Windows the note in
//! the registry that makes Chrome and Edge offer it by themselves.
//!
//! The store's extension and the one that comes with rustdm must not run in
//! the same browser: each would catch every download. So a browser that was
//! last heard with the bundled one is not offered the store's.

use super::Browser;
use crate::nmhost::origin::STORE_EXTENSION_ID;
use std::path::Path;

/// The extension's page in the store. Every supported browser can add it there.
pub fn page() -> String {
    format!("https://chromewebstore.google.com/detail/{STORE_EXTENSION_ID}")
}

/// The browsers that read offers from the registry.
#[cfg(any(windows, test))]
const OFFERED_IN: [Browser; 2] = [Browser::Chrome, Browser::Edge];

/// The browsers to offer the store's extension in, and those to leave alone:
/// they were last heard with the extension that comes with rustdm.
#[cfg(any(windows, test))]
fn split_offers(data_dir: &Path) -> (Vec<Browser>, Vec<Browser>) {
    OFFERED_IN
        .into_iter()
        .partition(|browser| !super::seen::load(data_dir, *browser).is_some_and(|s| s.is_bundled()))
}

/// Have Chrome and Edge offer the store's extension the next time they start.
/// Returns the browsers that will. Safe to repeat.
#[cfg(windows)]
pub fn offer(data_dir: &Path) -> std::io::Result<Vec<Browser>> {
    let (offered, left_alone) = split_offers(data_dir);
    for browser in left_alone {
        windows::withdraw_in(windows::SOFTWARE_ROOT, browser)?;
    }
    for browser in &offered {
        windows::offer_in(windows::SOFTWARE_ROOT, *browser)?;
    }
    Ok(offered)
}

/// Only Windows has a place where a user's program may leave an offer.
#[cfg(not(windows))]
pub fn offer(_data_dir: &Path) -> std::io::Result<Vec<Browser>> {
    Ok(Vec::new())
}

/// Take the offer back from `browser`, which also removes the extension if
/// that is how it got there. False when there was none.
#[cfg(windows)]
pub fn withdraw(browser: Browser) -> std::io::Result<bool> {
    windows::withdraw_in(windows::SOFTWARE_ROOT, browser)
}

#[cfg(not(windows))]
pub fn withdraw(_browser: Browser) -> std::io::Result<bool> {
    Ok(false)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::nmhost::registry;
    use std::io;

    /// The registry root the keys go under; tests use a throwaway one.
    pub(super) const SOFTWARE_ROOT: &str = "Software";
    pub(super) const UPDATE_URL: &str = "update_url";
    /// Where browsers get the store's extensions; Edge takes it too.
    pub(super) const STORE_UPDATES: &str = "https://clients2.google.com/service/update2/crx";

    /// `None` for a browser that is not known to read offers.
    pub(super) fn key_for(root: &str, browser: Browser) -> Option<String> {
        let vendor = match browser {
            Browser::Chrome => r"Google\Chrome",
            Browser::Edge => r"Microsoft\Edge",
            Browser::Brave | Browser::Chromium | Browser::Vivaldi => return None,
        };
        Some(format!(r"{root}\{vendor}\Extensions\{STORE_EXTENSION_ID}"))
    }

    pub(super) fn offer_in(root: &str, browser: Browser) -> io::Result<()> {
        match key_for(root, browser) {
            Some(key) => registry::set_value(&key, UPDATE_URL, STORE_UPDATES),
            None => Ok(()),
        }
    }

    pub(super) fn withdraw_in(root: &str, browser: Browser) -> io::Result<bool> {
        key_for(root, browser).map_or(Ok(false), |key| registry::delete_key(&key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browsers::seen;
    use crate::nmhost::origin::BUNDLED_EXTENSION_ID;

    #[test]
    fn the_page_is_the_stores_and_names_the_extension() {
        assert_eq!(
            page(),
            "https://chromewebstore.google.com/detail/hdfgdanbfiphfhnblakaenlbfedipepc"
        );
    }

    #[test]
    fn a_browser_with_the_bundled_extension_is_not_offered_the_stores() {
        let dir = tempfile::tempdir().unwrap();
        let both = vec![Browser::Chrome, Browser::Edge];
        assert_eq!(split_offers(dir.path()), (both.clone(), vec![]));

        seen::mark(dir.path(), Browser::Chrome, BUNDLED_EXTENSION_ID, 1_000).unwrap();
        seen::mark(dir.path(), Browser::Edge, STORE_EXTENSION_ID, 1_000).unwrap();
        assert_eq!(
            split_offers(dir.path()),
            (vec![Browser::Edge], vec![Browser::Chrome])
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_offer_can_be_made_repeated_and_taken_back() {
        use super::windows::*;
        use crate::nmhost::registry;
        let root = format!(r"Software\rustdm-offer-test-{}", std::process::id());
        for browser in OFFERED_IN {
            let key = key_for(&root, browser).unwrap();
            offer_in(&root, browser).unwrap();
            offer_in(&root, browser).unwrap();
            assert_eq!(
                registry::get_value(&key, UPDATE_URL).unwrap().as_deref(),
                Some(STORE_UPDATES)
            );
            assert!(withdraw_in(&root, browser).unwrap());
            assert!(!withdraw_in(&root, browser).unwrap());
            // The empty keys above it, up to the throwaway root.
            let mut parent = key.as_str();
            while let Some(at) = parent.rfind('\\').filter(|_| parent.len() > root.len()) {
                parent = &parent[..at];
                let _ = registry::delete_key(parent);
            }
        }
        assert!(!withdraw_in(&root, Browser::Brave).unwrap());
    }
}
