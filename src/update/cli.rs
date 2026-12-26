//! `rdm update`: check, update, or go back to the version before.

use super::{
    fetch_setup, latest_newer, release_of, run_setup, updates_folder, Release, Sources, UpdateState,
};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateCommand {
    /// Only say whether a newer rustdm is out.
    Check,
    Update,
    Undo,
}

/// "What's new", cut to its first lines.
fn whats_new(release: &Release) -> String {
    release
        .notes
        .lines()
        .take(12)
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn run(
    command: UpdateCommand,
    data_dir: &Path,
    sources: &Sources,
    out: &mut impl Write,
) -> Result<(), String> {
    let write = |out: &mut dyn Write, text: String| {
        let _ = writeln!(out, "{text}");
    };
    if command == UpdateCommand::Undo {
        let state = UpdateState::load(data_dir);
        let previous = state
            .previous_setup
            .filter(|p| p.is_file())
            .ok_or("There is no earlier version to go back to.")?;
        write(out, format!("Going back with {} …", previous.display()));
        run_setup(&previous).map_err(|e| format!("couldn't start the setup: {e}"))?;
        write(
            out,
            "rustdm closes, installs it, and starts again.".to_string(),
        );
        return Ok(());
    }
    let client = crate::engine::build_client();
    let current = crate::VERSION;
    let Some(newer) = latest_newer(&client, sources, current).await? else {
        write(out, format!("rustdm is up to date ({current})."));
        return Ok(());
    };
    write(
        out,
        format!("rustdm {} is out (you have {current}).", newer.version),
    );
    if !newer.notes.is_empty() {
        write(out, format!("What's new:\n{}", whats_new(&newer)));
    }
    if !cfg!(windows) {
        // Installed with the system's package manager, so updated with it.
        let page = super::release_page();
        write(out, format!("Install its package from {page}"));
        return Ok(());
    }
    if command == UpdateCommand::Check {
        write(out, "Run `rdm update` to install it.".to_string());
        return Ok(());
    }
    let folder = updates_folder(data_dir);
    write(out, format!("Downloading rustdm {} …", newer.version));
    let setup = fetch_setup(&client, &newer, &folder).await?;
    // This version's own setup file, so `rdm update --undo` can come back.
    let mut state = UpdateState::load(data_dir);
    match release_of(&client, sources, current).await {
        Ok(Some(this)) => match fetch_setup(&client, &this, &folder).await {
            Ok(path) => state.previous_setup = Some(path),
            Err(e) => write(out, format!("(Undo won't be possible: {e})")),
        },
        _ => write(
            out,
            format!("(Undo won't be possible: {current} has no setup file on GitHub.)"),
        ),
    }
    state.newer = None;
    state
        .save(data_dir)
        .map_err(|e| format!("couldn't save the update state: {e}"))?;
    run_setup(&setup).map_err(|e| format!("couldn't start the setup: {e}"))?;
    write(
        out,
        format!(
            "Installing rustdm {}: rustdm closes, updates, and starts again.",
            newer.version
        ),
    );
    Ok(())
}
