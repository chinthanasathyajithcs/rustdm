//! Getting a browser ready to be connected: telling it about rustdm (the
//! host manifest, as `rdm browser install` does), and opening it.

use super::Browser;
use crate::nmhost::install;
use crate::tui::open_folder::spawn_detached;
use std::path::Path;

/// Where the Linux packages put rdm. They carry a host manifest for every
/// user, for these browsers.
#[cfg(unix)]
const PACKAGED_RDM: &str = "/usr/bin/rdm";

/// Whether `browser` already knows the rdm at `exe` from the Linux package,
/// so nothing is written in the user's own folder.
#[cfg(unix)]
pub(super) fn known_from_package(browser: Browser, exe: &Path) -> bool {
    exe == Path::new(PACKAGED_RDM)
        && matches!(browser, Browser::Chrome | Browser::Edge | Browser::Chromium)
}

#[cfg(not(unix))]
pub(super) fn known_from_package(_browser: Browser, _exe: &Path) -> bool {
    false
}

/// Tell the browsers about this rdm, so the extension can reach it.
pub fn register(browser: Browser) -> Result<(), String> {
    let exe = install::host_exe_path().map_err(|e| format!("rdm can't find itself: {e}"))?;
    if known_from_package(browser, &exe) {
        return Ok(());
    }
    install::install(&exe)
        .map(|_| ())
        .map_err(|e| format!("{} can't be told about rustdm: {e}", browser.name()))
}

/// Open the browser at `program`, or bring it forward; on `page` when given.
pub fn open(program: &Path, page: Option<&str>) -> std::io::Result<()> {
    spawn_detached(program.into(), page.into_iter().map(Into::into).collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_package_already_told_chrome_chromium_and_edge() {
        let packaged = Path::new("/usr/bin/rdm");
        assert!(known_from_package(Browser::Chrome, packaged));
        assert!(known_from_package(Browser::Edge, packaged));
        assert!(!known_from_package(Browser::Brave, packaged));
        assert!(!known_from_package(
            Browser::Chrome,
            Path::new("/home/me/rustdm/rdm")
        ));
    }
}
