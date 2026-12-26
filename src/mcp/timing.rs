//! Later and slower (N1d): `schedule`, `speed` and `move_first`, the words
//! for a download's set times, and the low-space note on `download`.

use super::answers::status_line;
use super::link::McpFailure;
use super::tools::{answer, failed, RustdmServer};
use crate::disk::SAFETY_MARGIN_BYTES;
use crate::ipc::protocol::{DaemonLimits, DiskSpace, DownloadSummary};
use crate::tui::format::{format_bytes, format_speed_cap};
use crate::units::parse_speed;
use crate::when::{local_text, local_zone, now_unix, parse_when, span_text};
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

const MINUTE: u64 = 60;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScheduleToolParams {
    /// Your downloads, such as ["dl_3", "dl_4"].
    pub ids: Vec<String>,
    /// When to start, in the user's local time: "23:30", "11 pm",
    /// "tomorrow 02:00", "in 2 hours" or "2026-12-18 02:00". Left out: start
    /// as usual. A running download stops and waits for this time.
    #[serde(default)]
    pub start_at: Option<String>,
    /// When to pause, in the same forms; it keeps what it has.
    #[serde(default)]
    pub pause_at: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SpeedParams {
    /// Downloads such as ["dl_3"]: yours, or the user's own that `list` shows.
    /// Leave out with `all`.
    #[serde(default)]
    pub ids: Option<Vec<String>>,
    /// Cap every rustdm download together, the user's own too. Only when the
    /// user asks to slow rustdm down as a whole.
    #[serde(default)]
    pub all: bool,
    /// Such as "2 MB/s" or "500 KB/s"; "none" removes the cap. At least 16 KB/s.
    pub limit: String,
    /// Only for this many minutes; then the cap from before comes back.
    #[serde(default)]
    pub for_minutes: Option<u64>,
}

/// A time the user gave, as unix seconds.
pub fn read_time(text: &str) -> Result<u64, String> {
    parse_when(text, now_unix(), &local_zone())
}

/// "23:30", "tomorrow 02:00" or "18 Dec 02:00" in the user's time.
pub fn time_words(at: u64) -> String {
    local_text(at)
}

/// "starts 23:30", "pauses 06:00" and "capped until 15:00" for a download
/// that has any of them.
pub fn schedule_words(d: &DownloadSummary) -> Vec<String> {
    let Some(schedule) = d.schedule else {
        return Vec::new();
    };
    let mut words = Vec::new();
    if let Some(at) = schedule.start_at {
        words.push(format!("starts {}", time_words(at)));
    }
    if let Some(at) = schedule.pause_at {
        words.push(format!("pauses {}", time_words(at)));
    }
    if let Some(cap) = schedule.speed_until {
        words.push(format!(
            "capped at {} until {}",
            format_speed_cap(d.max_bytes_per_sec),
            time_words(cap.until)
        ));
    }
    words
}

fn read_limit(text: &str) -> Result<u64, String> {
    let clean = text.trim().to_ascii_lowercase();
    match clean.as_str() {
        "none" | "no cap" | "no limit" | "unlimited" | "off" => Ok(0),
        _ => parse_speed(&clean).map_err(|_| {
            format!("can't read the speed \"{text}\": use \"2 MB/s\", \"500 KB/s\" or \"none\"")
        }),
    }
}

/// "at 2.0 MiB/s for 1 hour" or "with no cap".
fn cap_words(bytes_per_sec: u64, for_secs: Option<u64>) -> String {
    let cap = match bytes_per_sec {
        0 => "with no cap".to_string(),
        bps => format!("at {}", format_speed_cap(bps)),
    };
    match for_secs {
        Some(secs) => format!("{cap} for {}", span_text(secs)),
        None => cap,
    }
}

/// Warn when the drive can't take what is still coming to it.
fn space_words(space: DiskSpace) -> Option<String> {
    let needed = space.incoming_bytes.saturating_add(SAFETY_MARGIN_BYTES);
    (needed > space.free_bytes).then(|| {
        format!(
            "Low on space: downloads to this drive still need {}, but only {} is free. Tell the user; they may need to free up space or pick another folder.",
            format_bytes(space.incoming_bytes),
            format_bytes(space.free_bytes)
        )
    })
}

impl RustdmServer {
    /// The low-space warning for `folder`'s drive, when there is one.
    pub(super) async fn space_note(&self, folder: &Path) -> Option<String> {
        let space: DiskSpace = self
            .link
            .call("disk.space", Some(json!({ "folder": folder })))
            .await
            .ok()?;
        space_words(space)
    }

    pub(super) async fn set_times(&self, p: ScheduleToolParams) -> CallToolResult {
        let read = |text: &Option<String>| text.as_deref().map(read_time).transpose();
        let (start_at, pause_at) = match (read(&p.start_at), read(&p.pause_at)) {
            (Ok(start), Ok(pause)) => (start, pause),
            (Err(why), _) | (_, Err(why)) => return failed(&McpFailure::Refused(why)),
        };
        self.each_id(&p.ids, |id| async move {
            self.ai_download(&id).await?;
            let params = json!({
                "id": id, "start_at": start_at, "pause_at": pause_at,
                "by": "ai", "ai_app": self.app_name(),
            });
            self.link.call("download.schedule", Some(params)).await
        })
        .await
    }

    pub(super) async fn set_speed(&self, p: SpeedParams) -> CallToolResult {
        let bytes_per_sec = match read_limit(&p.limit) {
            Ok(bps) => bps,
            Err(why) => return failed(&McpFailure::Refused(why)),
        };
        let for_secs = p.for_minutes.map(|m| m.saturating_mul(MINUTE));
        match (p.all, p.ids) {
            (true, None) => self.cap_all(bytes_per_sec, for_secs).await,
            (false, Some(ids)) if !ids.is_empty() => {
                self.each_id(&ids, |id| async move {
                    self.slowable_download(&id).await?;
                    let params = json!({
                        "id": id, "max_bytes_per_sec": bytes_per_sec, "for_secs": for_secs,
                        "by": "ai", "ai_app": self.app_name(),
                    });
                    self.link.call("download.set_speed", Some(params)).await
                })
                .await
            }
            _ => failed(&McpFailure::Refused(
                "give `ids`, or `all` alone for every download".to_string(),
            )),
        }
    }

    async fn cap_all(&self, bytes_per_sec: u64, for_secs: Option<u64>) -> CallToolResult {
        let params = json!({
            "max_bytes_per_sec": bytes_per_sec, "speed_for_secs": for_secs,
            "by": "ai", "ai_app": self.app_name(),
        });
        let limits: Result<DaemonLimits, McpFailure> =
            self.link.call("daemon.set_limits", Some(params)).await;
        match limits {
            Ok(limits) => {
                let mut text = format!(
                    "All downloads together {}.",
                    cap_words(limits.max_bytes_per_sec, for_secs)
                );
                if let Some(cap) = limits.speed_until {
                    let after = match cap.then_bytes_per_sec {
                        0 => "no cap".to_string(),
                        bps => format_speed_cap(bps),
                    };
                    text.push_str(&format!(
                        " At {} it goes back to {after}.",
                        time_words(cap.until)
                    ));
                }
                answer(text, json!(limits))
            }
            Err(f) => failed(&f),
        }
    }

    pub(super) async fn move_to_front(&self, ids: &[String]) -> CallToolResult {
        // Last one first, so the first id ends up at the very front.
        let mut moved = Vec::new();
        for id in ids.iter().rev() {
            let result: Result<DownloadSummary, McpFailure> = async {
                self.ai_download(id).await?;
                let params = json!({
                    "id": id, "position": "top", "by": "ai", "ai_app": self.app_name(),
                });
                self.link.call("download.move", Some(params)).await
            }
            .await;
            if let Err(McpFailure::Updated) = result {
                return failed(&McpFailure::Updated);
            }
            moved.push((id.clone(), result));
        }
        moved.reverse();
        let lines: Vec<String> = moved
            .iter()
            .map(|(id, r)| match r {
                Ok(d) => status_line(d),
                Err(f) => format!("{id}: {}", super::answers::failure_text(f)),
            })
            .collect();
        let text = format!("Moved to the front of the queue:\n{}", lines.join("\n"));
        answer(
            text,
            json!({ "moved": moved.iter().filter(|(_, r)| r.is_ok()).map(|(id, _)| id).collect::<Vec<_>>() }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_read_people_s_words() {
        assert_eq!(read_limit("2 MB/s"), Ok(2 * 1024 * 1024));
        assert_eq!(read_limit("500 KB/s"), Ok(500 * 1024));
        assert_eq!(read_limit("None"), Ok(0));
        assert!(read_limit("fast").unwrap_err().contains("2 MB/s"));
    }

    #[test]
    fn caps_in_words() {
        assert_eq!(cap_words(0, None), "with no cap");
        assert_eq!(
            cap_words(1024 * 1024, Some(3600)),
            "at 1.0 MiB/s for 1 hour"
        );
    }

    #[test]
    fn space_is_short_only_when_what_comes_does_not_fit() {
        let gib = 1 << 30;
        let fits = DiskSpace {
            free_bytes: 10 * gib,
            incoming_bytes: 2 * gib,
        };
        assert_eq!(space_words(fits), None);
        let short = DiskSpace {
            free_bytes: 2 * gib,
            incoming_bytes: 5 * gib,
        };
        let text = space_words(short).unwrap();
        assert!(
            text.contains("5.0 GiB") && text.contains("2.0 GiB"),
            "{text}"
        );
    }
}
