//! `rustdm.exe` opens the `rdm.exe` beside it in a console window of its own.
//! Here this test program, copied under that name, stands in for `rdm.exe`.
#![cfg(windows)]

use std::ffi::c_void;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const REPORT: &str = "window.txt";

#[link(name = "kernel32")]
extern "system" {
    fn GetConsoleWindow() -> *mut c_void;
}
#[link(name = "user32")]
extern "system" {
    fn IsWindowVisible(window: *mut c_void) -> i32;
}

fn this_exe() -> PathBuf {
    std::env::current_exe().unwrap()
}

fn is_stand_in() -> bool {
    this_exe().file_name().is_some_and(|name| name == "rdm.exe")
}

/// Run as `rdm.exe`: note whether there is a window to see.
#[test]
fn stand_in_for_rdm() {
    if !is_stand_in() {
        return;
    }
    // SAFETY: plain calls; a null window is not visible.
    let visible = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        unsafe { IsWindowVisible(GetConsoleWindow()) != 0 }
    });
    let folder = std::env::current_dir().unwrap();
    let fresh = folder.join("window.new");
    std::fs::write(&fresh, format!("{visible}\n{}", folder.display())).unwrap();
    std::fs::rename(fresh, folder.join(REPORT)).unwrap();
}

#[test]
fn the_starter_opens_rdm_in_a_window_even_when_its_output_is_taken() {
    if is_stand_in() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let starter = dir.path().join("rustdm.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_rustdm"), &starter).unwrap();
    std::fs::copy(this_exe(), dir.path().join("rdm.exe")).unwrap();

    // `output` gives the starter pipes, as a program that runs it may.
    let ran = std::process::Command::new(&starter).output().unwrap();
    assert!(ran.status.success());

    let report = dir.path().join(REPORT);
    let until = Instant::now() + Duration::from_secs(30);
    while !report.is_file() {
        assert!(
            Instant::now() < until,
            "rdm.exe did not start; is a rustdm dashboard open?"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let said = std::fs::read_to_string(&report).unwrap();
    let (visible, folder) = said.split_once('\n').unwrap();
    assert_eq!(visible, "true", "rdm.exe has no window");
    assert_eq!(
        std::fs::canonicalize(folder).unwrap(),
        std::fs::canonicalize(dir.path()).unwrap()
    );
    // The stand-in ends right after its report; its files are free then.
    std::thread::sleep(Duration::from_secs(1));
}
