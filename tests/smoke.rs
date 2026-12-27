#[test]
fn library_exposes_version() {
    assert_eq!(rustdm::VERSION, env!("CARGO_PKG_VERSION"));
}

/// The daemon asks a new rdm whether it may write in a folder, and reads only
/// how it ended.
#[test]
fn can_write_answers_with_its_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let ends_well = |folder: &std::path::Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_rdm"))
            .arg(rustdm::folder_guard::CHECK_COMMAND)
            .arg(folder)
            .status()
            .unwrap()
            .success()
    };
    assert!(ends_well(dir.path()));
    assert!(!ends_well(&dir.path().join("gone")));
}
