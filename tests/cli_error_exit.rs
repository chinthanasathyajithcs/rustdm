//! A script or another program that runs `rdm` gets its error and its exit
//! code at once: rdm waits for Enter only in a window someone can see.
#![cfg(windows)]

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Run on a console of its own that has no window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const LONG_ENOUGH: Duration = Duration::from_secs(10);

#[test]
fn an_error_does_not_wait_for_enter_when_no_one_can_press_it() {
    let mut rdm = Command::new(env!("CARGO_BIN_EXE_rdm"))
        .args(["--endpoint", r"\\.\pipe\rustdm-test-no-one-here"])
        .args(["speed", "dl_1", "1M"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    // Held open, as by a program that never types anything.
    let input = rdm.stdin.take();

    let started = Instant::now();
    while rdm.try_wait().unwrap().is_none() {
        if started.elapsed() > LONG_ENOUGH {
            rdm.kill().unwrap();
            panic!("rdm still waits after {LONG_ENOUGH:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(input);

    let output = rdm.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("error: "), "{said}");
    assert!(!said.contains("Press Enter"), "{said}");
}

/// As the Windows setup runs its steps: a real console, but a hidden one.
#[test]
fn an_error_does_not_wait_for_enter_in_a_hidden_window() {
    let rdm = std::path::absolute(env!("CARGO_BIN_EXE_rdm")).unwrap();
    let script = format!(
        r"$p = Start-Process -FilePath '{}' -ArgumentList '--endpoint \\.\pipe\rustdm-test-no-one-here speed dl_1 1M' -WindowStyle Hidden -PassThru; if ($p.WaitForExit({})) {{ 'ended' }} else {{ $p.Kill(); 'still waits' }}",
        rdm.display(),
        LONG_ENOUGH.as_millis()
    );
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        said.trim(),
        "ended",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
