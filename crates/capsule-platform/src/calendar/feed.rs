// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Private calendar links, as Google Calendar, Outlook, iCloud, and Nextcloud
//! give them out. A link lets anyone read the calendar, so it is never logged
//! and never put on a command line.

use super::{choose, ics, Source, DAY_MS};
use capsule_core::{Meeting, MEETING_LATE_MS};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

const FILE: &str = "calendar.txt";
const MAX_FILE: u64 = 64 * 1024;
const MAX_LINKS: usize = 10;
const MAX_DOWNLOAD: u64 = 10 * 1024 * 1024;
const REFRESH_MS: u64 = 10 * 60_000;
/// For a link that has never worked, as when the network is not up yet.
const RETRY_MS: u64 = 60_000;
const EXPAND_MS: u64 = 5 * 60_000;

/// The link itself follows on the standard input.
const CURL_ARGS: &[&str] = &[
    "--location",
    "--max-redirs",
    "5",
    "--max-filesize",
    "10M",
    "--config",
    "-",
];

#[cfg(any(windows, target_os = "linux"))]
const TEMPLATE: &str = "\
# LiveCapsule reads your next meeting from the calendar links in this file.
#
# Paste the private link of your calendar below, one per line, and save.
# Google Calendar calls it \"Secret address in iCal format\". In Outlook,
# publish the calendar and copy its ICS link.
#
# Anyone who has such a link can read your calendar, so keep this file to
# yourself.

";

/// The links in `calendar.txt`, and the numbers of the lines that are not one.
fn parse_links(text: &str) -> (Vec<String>, Vec<usize>) {
    let mut links: Vec<String> = Vec::new();
    let mut refused = Vec::new();
    for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match parse_link(line) {
            Some(link) if links.len() < MAX_LINKS => {
                if !links.contains(&link) {
                    links.push(link);
                }
            }
            _ => refused.push(index + 1),
        }
    }
    (links, refused)
}

fn parse_link(line: &str) -> Option<String> {
    let (scheme, rest) = line.split_once("://")?;
    let secure = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("webcal");
    let plain = !rest.chars().any(|c| c.is_whitespace() || c.is_control());
    (secure && plain && !rest.is_empty() && !rest.starts_with('/'))
        .then(|| format!("https://{rest}"))
}

/// The line of curl's config that names the link.
fn curl_config(url: &str) -> Option<String> {
    if url.chars().any(char::is_control) {
        return None;
    }
    let quoted = url.replace('\\', "\\\\").replace('"', "\\\"");
    Some(format!("url = \"{quoted}\"\n"))
}

fn download(mut curl: Command, url: &str) -> Result<String, String> {
    let config = curl_config(url).ok_or("the link has control characters")?;
    let mut child = curl
        .args(CURL_ARGS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("curl did not start: {error}"))?;
    let sent = child
        .stdin
        .take()
        .ok_or_else(|| io::ErrorKind::BrokenPipe.into())
        .and_then(|mut stdin| stdin.write_all(config.as_bytes()));
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .map(|out| out.take(MAX_DOWNLOAD + 1).read_to_end(&mut bytes));
    let complete = matches!(read, Some(Ok(_))) && bytes.len() as u64 <= MAX_DOWNLOAD;
    // curl may still be writing when the size cap was hit.
    if sent.is_err() || !complete {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(format!("curl failed, {status}"));
    }
    if sent.is_err() || !complete {
        return Err("the download was too large or broke off".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(any(windows, target_os = "linux"))]
fn fetch(url: &str) -> Result<String, String> {
    download(crate::curl::command(), url)
}

/// The same folder as the settings file.
#[cfg(any(windows, target_os = "linux"))]
pub fn link_file() -> Option<PathBuf> {
    // The XDG spec says relative values must be ignored.
    let folder = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    #[cfg(windows)]
    let dir = folder("APPDATA")?.join("LiveCapsule");
    #[cfg(target_os = "linux")]
    let dir = folder("XDG_CONFIG_HOME")
        .or_else(|| folder("HOME").map(|home| home.join(".config")))?
        .join("livecapsule");
    Some(dir.join(FILE))
}

/// Whether there is a link to read.
#[cfg(any(windows, target_os = "linux"))]
pub fn has_link() -> bool {
    link_file().is_some_and(|path| !read_links(&path).is_empty())
}

/// The file to edit, made with an explanation inside if it is not there yet.
#[cfg(any(windows, target_os = "linux"))]
pub fn prepare_link_file() -> Result<PathBuf, String> {
    let path = link_file().ok_or("there is no settings folder")?;
    create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

#[cfg(any(windows, target_os = "linux"))]
fn create(path: &Path) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Only its owner may read it.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Ok(mut file) => file.write_all(TEMPLATE.as_bytes()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

struct Feed {
    url: String,
    /// The last one that could be read, kept when a refresh fails.
    calendar: Option<ics::Calendar>,
}

pub struct Feeds {
    path: Option<PathBuf>,
    fetch: fn(&str) -> Result<String, String>,
    /// When the file was last changed, and its size.
    stamp: Option<(SystemTime, u64)>,
    feeds: Vec<Feed>,
    fetched_at: Option<u64>,
    expanded_at: Option<u64>,
    upcoming: Vec<Meeting>,
}

impl Feeds {
    #[cfg(any(windows, target_os = "linux"))]
    pub fn system() -> Self {
        Self::new(link_file(), fetch)
    }

    fn new(path: Option<PathBuf>, fetch: fn(&str) -> Result<String, String>) -> Self {
        Self {
            path,
            fetch,
            stamp: None,
            feeds: Vec::new(),
            fetched_at: None,
            expanded_at: None,
            upcoming: Vec::new(),
        }
    }

    /// Takes up the links anew when the file has changed.
    fn reload(&mut self) {
        let stamp = self.path.as_deref().and_then(stamp_of);
        if stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        let links = self.path.as_deref().map(read_links).unwrap_or_default();
        let mut old = std::mem::take(&mut self.feeds);
        self.feeds = links
            .into_iter()
            .map(|url| match old.iter().position(|feed| feed.url == url) {
                Some(at) => old.swap_remove(at),
                None => Feed {
                    url,
                    calendar: None,
                },
            })
            .collect();
        self.fetched_at = None;
        self.expanded_at = None;
    }

    fn refresh(&mut self, now: u64) {
        let every = if self.feeds.iter().all(|feed| feed.calendar.is_some()) {
            REFRESH_MS
        } else {
            RETRY_MS
        };
        // A clock set back also counts as due.
        let due = self
            .fetched_at
            .is_none_or(|at| now.checked_sub(at).is_none_or(|age| age >= every));
        if !due {
            return;
        }
        self.fetched_at = Some(now);
        self.expanded_at = None;
        for (index, feed) in self.feeds.iter_mut().enumerate() {
            let number = index + 1;
            match (self.fetch)(&feed.url) {
                Ok(text) => match ics::parse(&text) {
                    Some(calendar) => feed.calendar = Some(calendar),
                    None => log::warn!("calendar link {number} did not give a calendar"),
                },
                Err(error) => log::warn!("calendar link {number} could not be fetched: {error}"),
            }
        }
    }

    /// Recurring meetings need working out, so not at every look.
    fn expand(&mut self, now: u64) {
        let fresh = self
            .expanded_at
            .is_some_and(|at| now.checked_sub(at).is_some_and(|age| age < EXPAND_MS));
        if fresh {
            return;
        }
        self.expanded_at = Some(now);
        // Wide enough to stay complete until the next time.
        let from = now.saturating_sub(MEETING_LATE_MS);
        let to = now.saturating_add(DAY_MS + EXPAND_MS);
        self.upcoming = self
            .feeds
            .iter()
            .filter_map(|feed| feed.calendar.as_ref())
            .flat_map(|calendar| ics::starting_between(calendar, from, to, &chrono::Local))
            .collect();
    }
}

impl Source for Feeds {
    fn next(&mut self, now: u64) -> Option<Meeting> {
        self.reload();
        self.refresh(now);
        self.expand(now);
        choose(&self.upcoming, now)
    }

    fn off(&mut self) {
        *self = Self::new(self.path.take(), self.fetch);
    }
}

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    Some((meta.modified().ok()?, meta.len()))
}

fn read_links(path: &Path) -> Vec<String> {
    let mut text = String::new();
    let read = fs::File::open(path).and_then(|file| file.take(MAX_FILE).read_to_string(&mut text));
    if let Err(error) = read {
        if error.kind() != io::ErrorKind::NotFound {
            log::warn!("could not read {}: {error}", path.display());
        }
        return Vec::new();
    }
    let (links, refused) = parse_links(&text);
    for line in refused {
        log::warn!(
            "line {line} of {} is not an https calendar link, or is one too many",
            path.display()
        );
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn reads_links_from_the_file() {
        let text = "\u{feff}# work\r\n\r\n  https://example.com/a.ics  \r\n\
                    webcal://example.com/b.ics\nWEBCAL://example.com/b.ics\n\
                    http://example.com/c.ics\nexample.com\nhttps://a b\nfile:///etc/passwd\nhttps:///x";
        let (links, refused) = parse_links(text);
        assert_eq!(
            links,
            ["https://example.com/a.ics", "https://example.com/b.ics"]
        );
        assert_eq!(refused, [6, 7, 8, 9, 10]);
    }

    #[test]
    fn takes_only_so_many_links() {
        let text: String = (0..12)
            .map(|n| format!("https://example.com/{n}\n"))
            .collect();
        assert_eq!(parse_links(&text).0.len(), MAX_LINKS);
    }

    #[test]
    fn quotes_the_link_for_curl() {
        assert_eq!(
            curl_config(r#"https://example.com/a"b\c?d=1&e=#f"#).as_deref(),
            Some("url = \"https://example.com/a\\\"b\\\\c?d=1&e=#f\"\n")
        );
        assert_eq!(curl_config("https://example.com/\noutput = x"), None);
    }

    static FETCHES: AtomicUsize = AtomicUsize::new(0);

    /// Works once, then the network is gone.
    fn fetch_once(_url: &str) -> Result<String, String> {
        match FETCHES.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Review\r\n\
                     DTSTART:20300101T100000Z\r\nDTEND:20300101T110000Z\r\n\
                     END:VEVENT\r\nEND:VCALENDAR\r\n"
                    .into(),
            ),
            _ => Err("offline".into()),
        }
    }

    #[test]
    fn keeps_the_last_good_calendar() {
        let dir = std::env::temp_dir().join(format!("capsule-calendar-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("folder");
        let path = dir.join(FILE);
        let mut feeds = Feeds::new(Some(path.clone()), fetch_once);
        // 2030-01-01 09:00 UTC, an hour before the meeting.
        let now = 1_893_488_400_000;

        assert_eq!(feeds.next(now), None);
        assert_eq!(FETCHES.load(Ordering::SeqCst), 0);

        fs::write(&path, "https://example.com/private.ics\n").expect("links");
        let title = |m: Option<Meeting>| m.map(|m| m.title);
        assert_eq!(title(feeds.next(now)).as_deref(), Some("Review"));
        assert_eq!(title(feeds.next(now + 1000)).as_deref(), Some("Review"));
        assert_eq!(FETCHES.load(Ordering::SeqCst), 1);
        let later = now + REFRESH_MS;
        assert_eq!(title(feeds.next(later)).as_deref(), Some("Review"));
        assert_eq!(FETCHES.load(Ordering::SeqCst), 2);

        fs::write(&path, "# none\n").expect("links");
        assert_eq!(feeds.next(later), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
