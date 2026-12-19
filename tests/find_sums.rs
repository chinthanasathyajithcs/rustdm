//! SHA-256 files a page links to beside its downloads: the hash goes with
//! the file, so it is checked when it finishes. A wrong match would call a
//! good download broken, so doubt means no hash.

use rustdm::engine::build_client;
use rustdm::find::{find_files, FoundFiles};
use rustdm::testing::{pattern_bytes, Route, TestServer};

fn hash(c: char) -> String {
    c.to_string().repeat(64)
}

/// A page at `/pub/` linking `files` and `sums` (path, text).
async fn read(files: &[&str], sums: &[(&str, String)]) -> (FoundFiles, TestServer) {
    let link = |path: &str| format!(r#"<a href="{path}">{path}</a>"#);
    let page: String = files
        .iter()
        .copied()
        .chain(sums.iter().map(|(path, _)| *path))
        .map(link)
        .collect();
    let mut routes = vec![(
        "/pub/".to_string(),
        Route::ok(page.into_bytes()).with_header("Content-Type", "text/html"),
    )];
    routes.extend(
        files
            .iter()
            .zip(10..)
            .map(|(path, size)| (path.to_string(), Route::ok(pattern_bytes(size)))),
    );
    routes.extend(
        sums.iter()
            .map(|(path, text)| (path.to_string(), Route::ok(text.as_bytes()))),
    );
    let server = TestServer::start_routes(routes).await;
    let found = find_files(&build_client(), &server.url().join("/pub/").unwrap())
        .await
        .unwrap();
    (found, server)
}

fn hash_of(found: &FoundFiles, path: &str) -> Option<String> {
    let file = found.files.iter().find(|f| f.url.ends_with(path));
    file.unwrap_or_else(|| panic!("{path} is not listed"))
        .sha256
        .clone()
}

#[tokio::test]
async fn one_list_for_the_folder_gives_each_file_its_hash() {
    let list = format!("{} *a.iso\n{}  b.iso\n", hash('a'), hash('b'));
    let (found, _) = read(
        &["/pub/a.iso", "/pub/b.iso", "/pub/c.iso"],
        &[
            ("/pub/SHA256SUMS", list),
            ("/pub/SHA256SUMS.gpg", hash('f')),
        ],
    )
    .await;
    assert_eq!(hash_of(&found, "/pub/a.iso"), Some(hash('a')));
    assert_eq!(hash_of(&found, "/pub/b.iso"), Some(hash('b')));
    assert_eq!(hash_of(&found, "/pub/c.iso"), None);
}

/// Blender's folder: one list for each version, and only the suggested
/// version's is worth reading.
#[tokio::test]
async fn of_many_lists_the_suggested_files_is_read() {
    let files: Vec<String> = (1..=23).map(|n| format!("/pub/tool-4.{n}.zip")).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let sums: Vec<(String, String)> = (1..=23)
        .map(|n| {
            let hash = format!("{n:064x}");
            (
                format!("/pub/tool-4.{n}.sha256"),
                format!("{hash}  tool-4.{n}.zip"),
            )
        })
        .collect();
    let sums: Vec<(&str, String)> = sums.iter().map(|(p, t)| (p.as_str(), t.clone())).collect();
    let (found, server) = read(&files, &sums).await;
    assert_eq!(
        hash_of(&found, "/pub/tool-4.23.zip"),
        Some(format!("{:064x}", 23))
    );
    let read: Vec<String> = server
        .requests()
        .into_iter()
        .map(|r| r.path)
        .filter(|p| p.ends_with(".sha256"))
        .collect();
    assert_eq!(read, ["/pub/tool-4.23.sha256"]);
}

#[tokio::test]
async fn a_file_with_only_a_hash_is_for_the_file_it_is_named_after() {
    let (found, _) = read(
        &["/pub/tool.zip", "/pub/other.pdf"],
        &[("/pub/tool.zip.sha256", format!("{}\n", hash('c')))],
    )
    .await;
    assert_eq!(hash_of(&found, "/pub/tool.zip"), Some(hash('c')));
    assert_eq!(hash_of(&found, "/pub/other.pdf"), None);
}

#[tokio::test]
async fn two_files_of_one_name_get_the_hash_of_their_own_folder() {
    let (found, _) = read(
        &["/pub/x64/setup.pdf", "/pub/arm/setup.pdf"],
        &[("/pub/x64/SHA256SUMS", format!("{}  setup.pdf", hash('a')))],
    )
    .await;
    assert_eq!(hash_of(&found, "/pub/x64/setup.pdf"), Some(hash('a')));
    assert_eq!(hash_of(&found, "/pub/arm/setup.pdf"), None);
}

#[tokio::test]
async fn lists_that_disagree_give_no_hash() {
    let (found, _) = read(
        &["/pub/a.zip"],
        &[
            ("/pub/SHA256SUMS", format!("{}  a.zip", hash('a'))),
            ("/pub/checksums.txt", format!("{}  a.zip", hash('b'))),
        ],
    )
    .await;
    assert_eq!(hash_of(&found, "/pub/a.zip"), None);
}

/// A page can link anything: another site's list says nothing about these
/// files.
#[tokio::test]
async fn a_list_on_another_site_is_not_read() {
    let other = TestServer::start_routes(vec![(
        "/SHA256SUMS".to_string(),
        Route::ok(format!("{}  a.zip", hash('e')).into_bytes()),
    )])
    .await;
    let mut elsewhere = other.url().join("/SHA256SUMS").unwrap();
    elsewhere.set_host(Some("localhost")).unwrap();
    let (found, _) = read(&["/pub/a.zip"], &[(elsewhere.as_str(), String::new())]).await;
    assert_eq!(hash_of(&found, "/pub/a.zip"), None);
    assert!(other.requests().is_empty());
}
