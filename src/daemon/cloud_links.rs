//! Google Drive and Dropbox links in rdmd (spec MCP1b, section 5).

use super::DaemonCore;
use crate::cloud::{recognise, CloudHosts, CloudLink, FOLDER_HINT, GOOGLE_DOC_HINT, ONEDRIVE_HINT};
use crate::ipc::protocol::{AddDownloadParams, AddedBy, RpcError, CODE_INVALID_PARAMS};
use url::Url;

impl DaemonCore {
    /// Reach the sites at `hosts` instead. For tests.
    pub fn with_cloud_hosts(mut self, hosts: CloudHosts) -> Self {
        self.cloud = hosts;
        self
    }

    /// An add of a share link as an add of the file it is about. One the
    /// browser sent is left alone: the browser already found the file.
    pub(super) fn cloud_add(
        &self,
        params: AddDownloadParams,
    ) -> Result<AddDownloadParams, RpcError> {
        if params.added_by == Some(AddedBy::Browser) {
            return Ok(params);
        }
        let Ok(url) = Url::parse(&params.url) else {
            return Ok(params);
        };
        let refused = match recognise(&url) {
            Some(CloudLink::DriveFolder { .. }) => Some(FOLDER_HINT),
            Some(CloudLink::GoogleDoc) => Some(GOOGLE_DOC_HINT),
            Some(CloudLink::OneDrive) => Some(ONEDRIVE_HINT),
            _ => None,
        };
        if let Some(hint) = refused {
            // The hint as it is: it is written for the user.
            return Err(RpcError::new(CODE_INVALID_PARAMS, hint, None));
        }
        Ok(match self.cloud.direct(&url) {
            Some((address, name)) => AddDownloadParams {
                url: address.to_string(),
                filename: params.filename.or(name),
                ..params
            },
            None => params,
        })
    }
}
