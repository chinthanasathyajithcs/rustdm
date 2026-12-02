//! What a page from Google or Dropbox means when the file was asked for (spec
//! MCP1b, section 5.3). Such a page is never the file.

use super::CloudHosts;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudPage {
    SignIn,
    VirusWarning,
    /// Too many downloads of this file lately.
    Quota,
    NoAccess,
    Gone,
    Other,
}

/// How much of a page is read for its title.
pub const PAGE_LIMIT: usize = 64 * 1024;

/// What the page at `final_url` is, from where it is, its status, or its title.
pub fn page_kind(final_url: &Url, status: u16, html: &str, hosts: &CloudHosts) -> CloudPage {
    if final_url.host_str() == Some(hosts.sign_in.as_str()) {
        return CloudPage::SignIn;
    }
    if matches!(status, 404 | 410) {
        return CloudPage::Gone;
    }
    match title(html) {
        Some(t) if t.contains("Virus scan warning") => CloudPage::VirusWarning,
        Some(t) if t.contains("Quota exceeded") => CloudPage::Quota,
        Some(t) if t.contains("Dropbox - No Access") => CloudPage::NoAccess,
        _ => CloudPage::Other,
    }
}

/// The text of the page's `<title>`, still as HTML.
pub(super) fn title(html: &str) -> Option<&str> {
    let start = html.find("<title>")? + "<title>".len();
    let end = html[start..].find("</title>")?;
    Some(html[start..start + end].trim())
}

/// What to tell the user, or Claude, about the page.
pub fn page_message(page: CloudPage) -> &'static str {
    match page {
        CloudPage::SignIn => "This link needs a sign-in.",
        CloudPage::Quota => {
            "Google is limiting downloads of this file. Try again later, usually within a day."
        }
        CloudPage::Gone => "This link doesn't open any more. Ask for a new one.",
        CloudPage::NoAccess => "Dropbox doesn't give access to this link. Ask for a new one.",
        CloudPage::VirusWarning | CloudPage::Other => {
            "The site answered with a web page instead of the file."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(url: &str, status: u16, html: &str) -> CloudPage {
        page_kind(
            &Url::parse(url).unwrap(),
            status,
            html,
            &CloudHosts::default(),
        )
    }

    const DRIVE: &str = "https://drive.usercontent.google.com/download?id=x";
    const DROPBOX: &str = "https://www.dropbox.com/scl/fi/k/a.pdf";

    #[test]
    fn each_page_is_told_by_where_it_is_its_status_or_its_title() {
        let title = |text: &str| format!("<html><head><title>{text}</title></head></html>");
        for (url, status, html, wanted) in [
            (
                "https://accounts.google.com/v3/signin/identifier?x=1",
                200,
                title("Google Drive: Sign-in"),
                CloudPage::SignIn,
            ),
            (DRIVE, 404, title("Error 404"), CloudPage::Gone),
            (DRIVE, 410, String::new(), CloudPage::Gone),
            (
                DRIVE,
                200,
                title("Google Drive - Virus scan warning"),
                CloudPage::VirusWarning,
            ),
            (
                DRIVE,
                200,
                title("Google Drive - Quota exceeded"),
                CloudPage::Quota,
            ),
            (
                DROPBOX,
                200,
                title("Dropbox - No Access - Simplify your life"),
                CloudPage::NoAccess,
            ),
            (DROPBOX, 200, title("Dropbox"), CloudPage::Other),
            (DRIVE, 200, "no title".to_string(), CloudPage::Other),
            (
                DRIVE,
                200,
                "<TITLE >Quota exceeded".to_string(),
                CloudPage::Other,
            ),
            (DRIVE, 200, String::new(), CloudPage::Other),
        ] {
            assert_eq!(kind(url, status, &html), wanted, "{url} {status} {html}");
        }
    }

    #[test]
    fn the_words_in_the_page_itself_do_not_count() {
        let html = "<title>notes</title><p>Quota exceeded, No Access, Virus scan warning</p>";
        assert_eq!(kind(DRIVE, 200, html), CloudPage::Other);
    }

    #[test]
    fn what_each_page_says() {
        for (page, text) in [
            (CloudPage::SignIn, "This link needs a sign-in."),
            (
                CloudPage::Quota,
                "Google is limiting downloads of this file. Try again later, usually within a day.",
            ),
            (
                CloudPage::Gone,
                "This link doesn't open any more. Ask for a new one.",
            ),
            (
                CloudPage::NoAccess,
                "Dropbox doesn't give access to this link. Ask for a new one.",
            ),
            (
                CloudPage::Other,
                "The site answered with a web page instead of the file.",
            ),
            (
                CloudPage::VirusWarning,
                "The site answered with a web page instead of the file.",
            ),
        ] {
            assert_eq!(page_message(page), text);
        }
    }
}
