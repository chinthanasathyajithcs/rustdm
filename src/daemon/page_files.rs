//! `page.find_files`: the files a download page links to (N1), without
//! adding any. Never sends a sign-in.

use super::{ai_rules, DaemonCore};
use crate::find::{find_files_except, FoundFiles};
use crate::ipc::protocol::{FindFilesParams, RpcError, CODE_INVALID_PARAMS, CODE_NETWORK_ERROR};
use url::Url;

impl DaemonCore {
    pub async fn find_page_files(&self, params: FindFilesParams) -> Result<FoundFiles, RpcError> {
        let page = Url::parse(params.url.trim())
            .map_err(|e| RpcError::invalid_params(format!("Invalid URL: {e}")))?;
        if !matches!(page.scheme(), "http" | "https") {
            return Err(RpcError::invalid_params(
                "Only http and https pages can be read",
            ));
        }
        let keep_local_out = params.ai && !self.ai_rules.local_network_ok;
        if keep_local_out {
            if let Some(host) = ai_rules::local_host(&page) {
                return Err(RpcError::new(
                    CODE_INVALID_PARAMS,
                    format!("{host} is on this computer or the home network: rustdm doesn't read pages there for an AI app"),
                    None,
                ));
            }
        }
        let found = match crate::find::github::target(&page, &self.cloud.github) {
            Some(target) => {
                crate::find::github::release_files(
                    &self.client,
                    &self.cloud.github_api,
                    &page,
                    &target,
                )
                .await
            }
            None => {
                find_files_except(&self.client, &page, |link| {
                    keep_local_out && ai_rules::local_host(link).is_some()
                })
                .await
            }
        };
        found.map_err(|why| {
            RpcError::new(
                CODE_NETWORK_ERROR,
                format!("Couldn't read the page: {why}"),
                None,
            )
        })
    }
}
