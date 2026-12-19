//! `link.check`: what a link is (a file, a video, a web page, or out of reach)
//! without adding a download (spec MCP1, section 4.4). Never sends a sign-in.

use super::{ai_rules, DaemonCore};
use crate::error::Error;
use crate::ipc::protocol::{LinkCheck, LinkCheckParams, LinkKind, LookUpParams, RpcError};
use crate::probe::{probe, Probe};
use crate::template::{pick_name, sanitize_component};
use url::Url;

impl DaemonCore {
    pub async fn check_link(&self, params: LinkCheckParams) -> Result<LinkCheck, RpcError> {
        let url = Url::parse(&params.url)
            .map_err(|e| RpcError::invalid_params(format!("Invalid URL: {e}")))?;
        if params.ai && !self.ai_rules.local_network_ok {
            if let Some(host) = ai_rules::local_host(&url) {
                return Ok(LinkCheck {
                    name: Some(host),
                    ..empty(LinkKind::Local)
                });
            }
        }
        let client = if params.ai {
            &self.ai_client
        } else {
            &self.client
        };
        if let Some(answer) = self.check_cloud_link(&url).await {
            return Ok(answer);
        }
        let found = match probe(client, &url).await {
            Ok(found) => found,
            Err(Error::HomeRedirect { host }) => {
                return Ok(LinkCheck {
                    name: Some(host),
                    ..empty(LinkKind::Local)
                })
            }
            Err(Error::LinkExpired { status }) => {
                return Ok(LinkCheck {
                    http_status: Some(status),
                    ..unreachable(format!("The server answered {status}"))
                })
            }
            Err(e) => return Ok(unreachable(e.to_string())),
        };
        if found.is_unwanted_web_page() || found.is_hls_playlist() {
            let ask = LookUpParams {
                url: params.url,
                context: None,
            };
            return Ok(match self.look_up_for_hover(ask).await {
                Ok(video) => LinkCheck {
                    kind: LinkKind::Video,
                    name: Some(video.title.clone()),
                    video: Some(video),
                    ..empty(LinkKind::Video)
                },
                // A browser hover stopped this lookup: not an answer about the link.
                Err(e) if e.message == "cancelled" => {
                    unreachable("the video lookup was interrupted; check the link again".into())
                }
                Err(e) => LinkCheck {
                    error: Some(e.message),
                    ..empty(LinkKind::Page)
                },
            });
        }
        Ok(file_found(&found))
    }
}

pub(super) fn file_found(found: &Probe) -> LinkCheck {
    let name = pick_name(found.content_disposition.as_deref(), &found.final_url);
    // The name it is saved under: one line, whatever the server sent.
    let safe = sanitize_component(&name);
    LinkCheck {
        name: Some(if safe.is_empty() {
            "download".to_string()
        } else {
            safe
        }),
        size_bytes: found.total,
        resumable: Some(found.ranges_supported),
        ..empty(LinkKind::File)
    }
}

pub(super) fn empty(kind: LinkKind) -> LinkCheck {
    LinkCheck {
        kind,
        name: None,
        size_bytes: None,
        resumable: None,
        video: None,
        error: None,
        http_status: None,
        unscanned: false,
        folder: None,
        hint: None,
    }
}

pub(super) fn unreachable(why: String) -> LinkCheck {
    LinkCheck {
        error: Some(why),
        ..empty(LinkKind::Unreachable)
    }
}
