// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Finds the video call link of an event. Whatever this returns gets opened in
//! the browser, and it comes from whoever sent the invitation, so it accepts
//! only a plain `https` address on a service it knows.

const SERVICES: [&str; 13] = [
    "zoom.us",
    "zoom.com",
    "meet.google.com",
    "teams.microsoft.com",
    "teams.live.com",
    "webex.com",
    "whereby.com",
    "meet.jit.si",
    "facetime.apple.com",
    "chime.aws",
    "bluejeans.com",
    "gotomeeting.com",
    "meet.goto.com",
];
const SCHEME: &str = "https://";
const MAX_LENGTH: usize = 2000;

/// The first link to a call in any of the fields, taken in order.
pub fn first_link<'a>(fields: impl IntoIterator<Item = &'a str>) -> Option<String> {
    fields.into_iter().find_map(find_link)
}

/// The first link to a call in free text, plain or HTML.
fn find_link(text: &str) -> Option<String> {
    // Lowercasing ASCII keeps every byte where it was.
    let lower = text.to_ascii_lowercase();
    lower.match_indices(SCHEME).find_map(|(start, _)| {
        let rest = text.get(start..)?;
        let end = rest
            .find(|c: char| c.is_whitespace() || c.is_control() || "<>\"'`".contains(c))
            .unwrap_or(rest.len());
        video_link(&tidy(rest.get(..end)?))
    })
}

/// Undoes HTML escaping and drops the punctuation that followed the address.
fn tidy(token: &str) -> String {
    let token = ["&lt;", "&gt;", "&quot;", "&nbsp;", "&#"]
        .iter()
        .filter_map(|entity| token.find(entity))
        .min()
        .and_then(|end| token.get(..end))
        .unwrap_or(token);
    token
        .replace("&amp;", "&")
        .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '|', '*', '&'])
        .to_string()
}

/// The address itself, if all of it is safe to open.
fn video_link(url: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_graphic() && !"\"'<>\\`{}|^".contains(c);
    if url.len() > MAX_LENGTH || !url.chars().all(plain) {
        return None;
    }
    let (scheme, rest) = url.split_at_checked(SCHEME.len())?;
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = authority.split_once(':').unwrap_or((authority, "443"));
    // This also turns away userinfo, percent escapes, and a second colon.
    let host_is_plain = host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !host_is_plain || port != "443" || !is_service(&host.to_ascii_lowercase()) {
        return None;
    }
    Some(format!("{SCHEME}{authority}{path}"))
}

fn is_service(host: &str) -> bool {
    SERVICES.iter().any(|service| {
        host.strip_suffix(service).is_some_and(|sub| {
            sub.is_empty() || (sub.ends_with('.') && !sub.starts_with('.') && !sub.contains(".."))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_known_services() {
        for url in [
            "https://zoom.us/j/123?pwd=abc",
            "https://us02web.zoom.us/j/123",
            "HTTPS://Meet.Google.com/abc-defg-hij",
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting%40thread.v2/0?context=%7b%7d",
            "https://teams.live.com/meet/1",
            "https://acme.webex.com/meet/room",
            "https://whereby.com:443/room",
            "https://meet.jit.si/room",
            "https://facetime.apple.com/join#v=1",
        ] {
            assert!(find_link(url).is_some(), "{url}");
        }
    }

    #[test]
    fn refuses_hostile_addresses() {
        for url in [
            "http://zoom.us/j/1",
            "file:///etc/passwd",
            "https://zoom.us@evil.example/j/1",
            "https://evil.example@zoom.us/j/1",
            "https://zoom.us:pw@evil.example",
            "https://zoom.us.evil.example/j/1",
            "https://notzoom.us/j/1",
            "https://evil.example/?u=zoom.us",
            "https://evil.example/zoom.us",
            "https://evil.example#zoom.us",
            "https://evil.example\\@zoom.us/",
            "https://zoom.us\\.evil.example/",
            "https://zoom.us%2eevil.example/",
            "https://.zoom.us/",
            "https://a..zoom.us/",
            "https://zoom.us./",
            "https://zoom.us:8443/",
            "https://zoom\u{3002}us/",
            "https://z\u{43e}om.us/",
            "https:///zoom.us",
            "https://",
        ] {
            assert_eq!(find_link(url), None, "{url}");
        }
    }

    #[test]
    fn never_returns_spaces_or_control_characters() {
        for url in [
            "https://zoom.us/a b",
            "https://zoom.us/a\n",
            "https://zoom.us/\u{0}",
        ] {
            assert_eq!(video_link(url), None, "{url:?}");
        }
        let long = format!("https://zoom.us/{}", "a".repeat(MAX_LENGTH));
        assert_eq!(video_link(&long), None);
    }

    #[test]
    fn takes_a_link_out_of_text_and_html() {
        let expected = Some("https://zoom.us/j/1?pwd=x&from=y".to_string());
        for text in [
            "Join: https://zoom.us/j/1?pwd=x&from=y.",
            "(https://zoom.us/j/1?pwd=x&from=y)",
            "<a href=\"https://zoom.us/j/1?pwd=x&amp;from=y\">Join</a>",
            "&lt;https://zoom.us/j/1?pwd=x&amp;from=y&gt;",
            "<https://zoom.us/j/1?pwd=x&from=y><br>",
            "see https://example.com/agenda then https://zoom.us/j/1?pwd=x&from=y",
        ] {
            assert_eq!(find_link(text), expected, "{text}");
        }
    }

    #[test]
    fn fields_are_tried_in_order() {
        let fields = ["Room 4", "https://meet.google.com/a", "https://zoom.us/j/2"];
        assert_eq!(
            first_link(fields),
            Some("https://meet.google.com/a".to_string())
        );
    }
}
