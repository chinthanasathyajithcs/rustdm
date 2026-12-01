//! `link.check`: what a link is (a file, a video, a web page, or out of reach)
//! without adding a download (spec MCP1, section 4.4). Never sends a sign-in.

use super::DaemonCore;
use crate::error::Error;
use crate::ipc::protocol::{LinkCheck, LinkCheckParams, LinkKind, LookUpParams, RpcError};
use crate::probe::probe;
use crate::template::pick_name;
use url::Url;

impl DaemonCore {
    pub async fn check_link(&self, params: LinkCheckParams) -> Result<LinkCheck, RpcError> {
        let url = Url::parse(&params.url)
            .map_err(|e| RpcError::invalid_params(format!("Invalid URL: {e}")))?;
        let found = match probe(&self.client, &url).await {
            Ok(found) => found,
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
                Err(e) => LinkCheck {
                    error: Some(e.message),
                    ..empty(LinkKind::Page)
                },
            });
        }
        Ok(LinkCheck {
            name: Some(pick_name(
                found.content_disposition.as_deref(),
                &found.final_url,
            )),
            size_bytes: found.total,
            resumable: Some(found.ranges_supported),
            ..empty(LinkKind::File)
        })
    }
}

fn empty(kind: LinkKind) -> LinkCheck {
    LinkCheck {
        kind,
        name: None,
        size_bytes: None,
        resumable: None,
        video: None,
        error: None,
        http_status: None,
    }
}

fn unreachable(why: String) -> LinkCheck {
    LinkCheck {
        error: Some(why),
        ..empty(LinkKind::Unreachable)
    }
}
