//! What the small YouTube window shows, and what it leaves to the browser.
use crate::search::encode;

const HOME: &str = "https://www.youtube.com/";

/// The host of an `https` address, in small letters.
fn host(url: &str) -> Option<String> {
    let rest = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|_| &url[8..])?;
    let host = rest.split(['/', '?', '#', '\\']).next()?;
    // Whatever stands before an `@` is a name to sign in with, and only there to mislead.
    (!host.contains('@') && !host.is_empty()).then(|| host.split(':').next().unwrap_or(host).to_ascii_lowercase())
}
fn within(host: &str, site: &str) -> bool {
    host.strip_suffix(site).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}
fn youtube(url: &str) -> bool {
    host(url).is_some_and(|h| within(&h, "youtube.com") || h == "youtu.be")
}

/// Where to go for what was typed: a link to YouTube as it is, words as a search, nothing as the first page.
pub fn address(typed: &str) -> String {
    match typed.trim() {
        "" => HOME.into(),
        t if youtube(t) => t.into(),
        t => format!("{HOME}results?search_query={}", encode(t)),
    }
}
/// `de`, `co.uk` or `com.vn`: what stands behind the name of Google in other countries.
fn country(end: &str) -> bool {
    let end = end.strip_prefix("com.").or(end.strip_prefix("co.")).unwrap_or(end);
    end.len() == 2 && end.bytes().all(|b| b.is_ascii_lowercase())
}
/// Whether a page belongs into the window: YouTube, and the pages of Google for signing in and for consent.
pub fn stays(url: &str) -> bool {
    url == "about:blank" || youtube(url) || host(url).is_some_and(|h| within(&h, "google.com") || h.strip_prefix("accounts.google.").is_some_and(country))
}
/// Whether that is the page of one video.
pub fn video(url: &str) -> bool {
    youtube(url) && url.split(['?', '#']).next().is_some_and(|p| p.ends_with("/watch"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn words_are_searched_and_links_are_opened() {
        assert_eq!(address(" "), HOME);
        assert_eq!(address("sơn tùng & mtp"), "https://www.youtube.com/results?search_query=s%C6%A1n%20t%C3%B9ng%20%26%20mtp");
        for link in ["https://www.youtube.com/watch?v=a", "https://youtu.be/a", "https://music.youtube.com/"] {
            assert_eq!(address(link), link);
        }
        for other in ["https://example.com/", "http://www.youtube.com/", "https://youtube.com.example.com/", "https://www.youtube.com@example.com/", "javascript:alert(1)"] {
            assert!(address(other).starts_with("https://www.youtube.com/results?"), "{other}");
        }
    }
    #[test]
    fn everything_else_is_for_the_browser() {
        for url in ["https://www.youtube.com/watch?v=a", "https://accounts.google.com/signin", "https://consent.youtube.com/m", "https://accounts.google.com.vn/x", "about:blank"] {
            assert!(stays(url), "{url}");
        }
        for url in ["https://example.com/", "https://notyoutube.com/", "https://youtube.com.example.com/", "http://youtube.com/", "file:///c:/a", "https://accounts.google.example.com/", "https://ă"]
        {
            assert!(!stays(url), "{url}");
        }
    }
    #[test]
    fn knows_the_page_of_a_video() {
        assert!(video("https://www.youtube.com/watch?v=a&t=3"));
        assert!(!video("https://www.youtube.com/") && !video("https://www.youtube.com/results?search_query=/watch") && !video("https://example.com/watch"));
    }
}
