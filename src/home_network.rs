//! This computer and the home network, which an AI app may reach only with
//! the user's OK: telling such an address, and refusing a redirect from a
//! public site to one.

use reqwest::redirect::{Attempt, Policy};
use std::net::{Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

/// Most redirects followed, as reqwest does by itself.
const MAX_REDIRECTS: usize = 10;

/// A public link redirected to `host`, at home.
#[derive(Debug, thiserror::Error)]
#[error("the link leads to {host}, on this computer or the home network")]
struct LeadsHome {
    host: String,
}

/// Build a client for what an AI app asks for: a public link that redirects
/// home fails (see `home_redirect`) without the address being opened. A link
/// that is at home itself was allowed by the user, so it may lead anywhere.
pub fn stay_public(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    builder.redirect(Policy::custom(|attempt: Attempt<'_>| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        let began_at_home = attempt.previous().first().and_then(local_host).is_some();
        match local_host(attempt.url()) {
            Some(host) if !began_at_home => attempt.error(LeadsHome { host }),
            _ => attempt.follow(),
        }
    }))
}

/// The host at home a request was redirected to, when that is why it failed.
pub fn home_redirect(error: &reqwest::Error) -> Option<String> {
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        if let Some(home) = cause.downcast_ref::<LeadsHome>() {
            return Some(home.host.clone());
        }
        source = cause.source();
    }
    None
}

/// The link's host when it is this computer or the home network: `localhost`,
/// a `.local` name, or a loopback, private, link-local or unspecified address.
/// A name that only resolves to such an address is not caught.
pub fn local_host(url: &Url) -> Option<String> {
    let local = match url.host()? {
        Host::Domain(name) => {
            let name = name.to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
        }
        Host::Ipv4(ip) => local_v4(ip),
        Host::Ipv6(ip) => local_v6(ip),
    };
    local.then(|| url.host_str().unwrap_or_default().to_string())
}

fn local_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
}

fn local_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return local_v4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || first & 0xfe00 == 0xfc00 // unique local, fc00::/7
        || first & 0xffc0 == 0xfe80 // link local, fe80::/10
}
