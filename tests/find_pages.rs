//! What is suggested on real download pages, as a Windows computer sees
//! them. `fixtures/pages` holds their links and menus as they were on
//! 2026-12-19, with every address made local (`/host/path`); each link named
//! like a file is served as a small file of that name.

use rustdm::engine::build_client;
use rustdm::find::links::page_links;
use rustdm::find::names::{Arch, Computer, Os};
use rustdm::find::{find_files_for, FoundFiles};
use rustdm::testing::{pattern_bytes, Route, TestServer};
use std::collections::HashMap;
use url::Url;

const WIN64: Computer = Computer {
    os: Os::Windows,
    arch: Arch::X64,
};

/// Read the first of `pages` (path and HTML) with the others served too.
async fn read(pages: &[(&str, &str)]) -> FoundFiles {
    let site = Url::parse("http://site.example/").unwrap();
    let mut routes: HashMap<String, Route> = HashMap::new();
    for (path, html) in pages {
        for link in page_links(html, &site.join(path).unwrap()).links {
            let Some(name) = link.file_name() else {
                continue;
            };
            let disposition = format!("attachment; filename=\"{name}\"");
            let file =
                Route::ok(pattern_bytes(10)).with_header("Content-Disposition", &disposition);
            routes.insert(link.url.path().to_string(), file);
        }
    }
    for (path, html) in pages {
        let page = Route::ok(html.as_bytes()).with_header("Content-Type", "text/html");
        routes.insert(path.to_string(), page);
    }
    let server = TestServer::start_routes(routes.into_iter().collect()).await;
    let page = server.url().join(pages[0].0).unwrap();
    find_files_for(&build_client(), &page, |_| false, WIN64)
        .await
        .unwrap()
}

fn suggested(found: &FoundFiles) -> Vec<(&str, &str)> {
    found
        .files
        .iter()
        .filter(|f| f.suggested)
        .map(|f| (f.name.as_str(), f.why.as_deref().unwrap_or_default()))
        .collect()
}

macro_rules! page {
    ($name:literal) => {
        include_str!(concat!("fixtures/pages/", $name, ".html"))
    };
}

#[tokio::test]
async fn python_suggests_the_version_the_page_is_about() {
    let found = read(&[
        (
            "/www.python.org/downloads/release/python-3130/",
            page!("python"),
        ),
        ("/www.python.org/downloads/", page!("python_downloads")),
    ])
    .await;
    assert!(
        found
            .files
            .iter()
            .any(|f| f.name.starts_with("python-3.15.3")),
        "the newer version is still listed"
    );
    assert_eq!(
        suggested(&found),
        [("python-3.13.0-amd64.exe", "Windows 64-bit")]
    );
}

#[tokio::test]
async fn blender_suggests_the_newest_of_more_files_than_are_checked() {
    let found = read(&[(
        "/download.blender.org/release/Blender4.2/",
        page!("blender"),
    )])
    .await;
    assert_eq!(found.skipped.not_checked, 45);
    assert_eq!(
        suggested(&found),
        [("blender-4.2.23-windows-x64.msi", "newest, Windows 64-bit")]
    );
}

#[tokio::test]
async fn ubuntu_suggests_its_newest_disc_images() {
    let found = read(&[("/releases.ubuntu.com/24.04/", page!("ubuntu"))]).await;
    let names: Vec<&str> = suggested(&found)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        names,
        [
            "ubuntu-24.04.5-live-server-amd64.iso",
            "ubuntu-24.04.5.1-desktop-amd64.iso"
        ]
    );
}

#[tokio::test]
async fn gimp_suggests_its_installer_and_no_torrent() {
    let found = read(&[("/www.gimp.org/downloads/", page!("gimp"))]).await;
    assert_eq!(suggested(&found), [("gimp-3.2.8-setup.exe", "Windows")]);
}

#[tokio::test]
async fn pages_that_were_right_stay_right() {
    let names = |found: &FoundFiles| -> Vec<String> {
        suggested(found)
            .iter()
            .map(|(n, _)| n.to_string())
            .collect()
    };
    let vlc = read(&[("/www.videolan.org/vlc/", page!("vlc"))]).await;
    assert_eq!(names(&vlc), ["vlc-3.0.24-win64.exe"]);
    let sourceforge = read(&[(
        "/sourceforge.net/projects/sevenzip/files/",
        page!("sourceforge"),
    )])
    .await;
    assert_eq!(names(&sourceforge), ["7z2606-x64.exe"]);
    let obs = read(&[("/obsproject.com/download", page!("obs"))]).await;
    assert!(names(&obs).contains(&"OBS-Studio-33.0.3-Windows-x64-Installer.exe".to_string()));
    assert!(!names(&obs).iter().any(|n| n.ends_with(".torrent")));
}

#[tokio::test]
async fn node_says_the_browser_may_show_its_installers() {
    let found = read(&[("/nodejs.org/en/download", page!("node"))]).await;
    assert!(found.more_in_browser);
}
