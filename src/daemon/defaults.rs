//! Defaults for new downloads: resolving the built-in values and checking
//! what a client asks to change.

use crate::daemon::folder_check;
use crate::dirs::default_downloads_dir;
use crate::engine::{DEFAULT_CONNECTIONS, MAX_CONNECTIONS};
use crate::file_type::FileType;
use crate::ipc::protocol::{
    DownloadDefaults, RpcError, SavedDefaults, SetDefaultsParams, CODE_INVALID_PARAMS,
};
use std::path::Path;

/// An invalid-params error whose message starts with the field at fault, so a
/// client can show it under that field.
fn field_error(field: &str, detail: impl std::fmt::Display) -> RpcError {
    RpcError::new(CODE_INVALID_PARAMS, format!("{field}: {detail}"), None)
}

/// The saved defaults with every unset field filled in.
pub fn resolve(saved: &SavedDefaults) -> DownloadDefaults {
    DownloadDefaults {
        folder: saved.folder.clone().unwrap_or_else(default_downloads_dir),
        connections: saved.connections.unwrap_or(DEFAULT_CONNECTIONS),
        max_bytes_per_sec: saved.max_bytes_per_sec,
        show_claude_downloads: saved.show_claude_downloads.unwrap_or(true),
        ask_before_ai_downloads: saved.ask_before_ai_downloads.unwrap_or(false),
        ai_slows_any_download: saved.ai_slows_any_download.unwrap_or(true),
        ask_where_to_save: saved.ask_where_to_save.unwrap_or(true),
        sort_by_type: saved.sort_by_type.unwrap_or(false),
        keep_awake: saved.keep_awake.unwrap_or(true),
        unpack_finished: saved.unpack_finished.unwrap_or(false),
        remembered: saved.remembered.clone(),
    }
}

/// `saved` with the fields `params` gives, after checking each of them except
/// the folder (see `check_folder`). `check_speed` is the daemon's own speed rule.
pub fn updated(
    saved: &SavedDefaults,
    params: SetDefaultsParams,
    check_speed: impl Fn(u64) -> Result<(), RpcError>,
) -> Result<SavedDefaults, RpcError> {
    if let Some(n) = params.connections {
        if !(1..=MAX_CONNECTIONS).contains(&n) {
            return Err(field_error(
                "connections",
                format!("must be between 1 and {MAX_CONNECTIONS}"),
            ));
        }
    }
    if let Some(bps) = params.max_bytes_per_sec {
        check_speed(bps).map_err(|e| field_error("speed", e.message))?;
    }
    Ok(SavedDefaults {
        folder: params.folder.or_else(|| saved.folder.clone()),
        connections: params.connections.or(saved.connections),
        max_bytes_per_sec: params.max_bytes_per_sec.unwrap_or(saved.max_bytes_per_sec),
        show_claude_downloads: params.show_claude_downloads.or(saved.show_claude_downloads),
        ask_before_ai_downloads: params
            .ask_before_ai_downloads
            .or(saved.ask_before_ai_downloads),
        ai_slows_any_download: params.ai_slows_any_download.or(saved.ai_slows_any_download),
        ask_where_to_save: params.ask_where_to_save.or(saved.ask_where_to_save),
        sort_by_type: params.sort_by_type.or(saved.sort_by_type),
        keep_awake: params.keep_awake.or(saved.keep_awake),
        unpack_finished: params.unpack_finished.or(saved.unpack_finished),
        remembered: saved.remembered.clone(),
    })
}

/// Check the folder `params` asks for, if any. It touches the disk, so the
/// daemon runs it before taking its state lock.
pub fn check_folder(params: &SetDefaultsParams) -> Result<(), RpcError> {
    match &params.folder {
        Some(folder) => folder_check::check_folder(folder).map_err(|problem| {
            folder_check::blocked_error(&problem).unwrap_or_else(|| field_error("folder", problem))
        }),
        None => Ok(()),
    }
}

/// `saved` with `folder` remembered for files of type `kind`. The usual folder
/// is not kept but forgotten, so that a change of it in Settings still counts.
pub fn remembering(saved: &SavedDefaults, kind: FileType, folder: &Path) -> SavedDefaults {
    let mut remembered = saved.remembered.clone();
    if folder == resolve(saved).usual_folder(kind) {
        remembered.remove(&kind);
    } else {
        remembered.insert(kind, folder.to_path_buf());
    }
    SavedDefaults {
        remembered,
        ..saved.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_remembered_for_its_type_and_the_usual_one_forgets_it() {
        let saved = SavedDefaults {
            folder: Some("/dl".into()),
            ..Default::default()
        };
        let image = remembering(&saved, FileType::Image, Path::new("/pics"));
        let both = remembering(&image, FileType::Video, Path::new("/films"));
        assert_eq!(both.remembered[&FileType::Image], Path::new("/pics"));
        assert_eq!(both.remembered[&FileType::Video], Path::new("/films"));

        let forgotten = remembering(&both, FileType::Image, Path::new("/dl"));
        assert_eq!(forgotten.remembered.get(&FileType::Image), None);
        assert_eq!(forgotten.remembered.len(), 1);
    }

    #[test]
    fn another_setting_keeps_the_remembered_folders() {
        let saved = remembering(
            &SavedDefaults::default(),
            FileType::Image,
            Path::new("/pics"),
        );
        let changed = updated(&saved, ask_me(Some(true)), any_speed).unwrap();
        assert_eq!(changed.remembered, saved.remembered);
        assert_eq!(resolve(&changed).remembered, saved.remembered);
    }

    fn any_speed(_: u64) -> Result<(), RpcError> {
        Ok(())
    }

    fn ask_me(value: Option<bool>) -> SetDefaultsParams {
        SetDefaultsParams {
            ask_before_ai_downloads: value,
            ..Default::default()
        }
    }

    #[test]
    fn ask_me_is_off_when_never_set() {
        assert!(!resolve(&SavedDefaults::default()).ask_before_ai_downloads);
    }

    #[test]
    fn ask_me_turns_on_and_off() {
        let on = updated(&SavedDefaults::default(), ask_me(Some(true)), any_speed).unwrap();
        assert!(resolve(&on).ask_before_ai_downloads);
        let off = updated(&on, ask_me(Some(false)), any_speed).unwrap();
        assert!(!resolve(&off).ask_before_ai_downloads);
    }

    #[test]
    fn leaving_ask_me_out_keeps_it() {
        let on = updated(&SavedDefaults::default(), ask_me(Some(true)), any_speed).unwrap();
        let kept = updated(&on, ask_me(None), any_speed).unwrap();
        assert!(resolve(&kept).ask_before_ai_downloads);
    }
}
