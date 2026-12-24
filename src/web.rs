//! Talking to Freesound (search, through its API) and MyInstants (single links you paste).

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{fs, io, thread};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::store;

const FREESOUND: &str = "https://freesound.org/apiv2/search/";
pub const GET_A_KEY: &str = "https://freesound.org/apiv2/apply";
const INSTANTS: &str = "https://www.myinstants.com";
const MAX_DOWNLOAD: u64 = 50 << 20;

fn get(url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    ureq::get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(40)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .user_agent(concat!("MaterialBoard/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Turns a failed request into something worth reading.
fn explain(e: ureq::Error, site: &str) -> anyhow::Error {
    match e {
        ureq::Error::StatusCode(404) => anyhow::anyhow!("{site} doesn't have this sound"),
        ureq::Error::StatusCode(429) => {
            anyhow::anyhow!("{site} is limiting searches, try again in a minute")
        }
        ureq::Error::StatusCode(code) => anyhow::anyhow!("{site} answered with error {code}"),
        ureq::Error::Timeout(_) => anyhow::anyhow!("{site} took too long to answer"),
        ureq::Error::Json(_) => anyhow::anyhow!("{site} sent an answer that makes no sense"),
        e => {
            eprintln!("{site}: {e}");
            anyhow::anyhow!("{site} can't be reached, check your internet connection")
        }
    }
}

/// The scheme-less rest of an https address, if its host is `domain` or inside it.
fn on_site<'a>(url: &'a str, domain: &str) -> Option<&'a str> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let inside = host.strip_suffix(domain)?;
    (inside.is_empty() || inside.ends_with('.') && !inside.contains(['@', ':'])).then_some(path)
}

/// Saves a sound file. It only gets its name once complete, so half a file is never used.
pub fn download(url: &str, to: &Path) -> Result<()> {
    if on_site(url, "freesound.org").is_none() && on_site(url, "myinstants.com").is_none() {
        bail!("the sound is on an unexpected site");
    }
    let mut answer = get(url).call().map_err(|e| explain(e, "The site"))?;
    let mut sound = vec![];
    let body = answer.body_mut().as_reader();
    body.take(MAX_DOWNLOAD + 1).read_to_end(&mut sound)?;
    if sound.len() as u64 > MAX_DOWNLOAD {
        bail!("the file is too big");
    }
    fs::create_dir_all(to.parent().context("a file has a folder")?)?;
    let part = to.with_extension(format!("{:?}.part", thread::current().id()));
    fs::write(&part, sound)?;
    fs::rename(part, to)?;
    Ok(())
}

pub fn open_in_browser(url: &str) -> Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("the browser did not open")?;
    thread::spawn(move || child.wait());
    Ok(())
}

// ---- Freesound ----

fn key_file() -> PathBuf {
    store::config_dir().join("materialboard/freesound-key")
}

pub fn key() -> Option<String> {
    let key = fs::read_to_string(key_file()).ok()?;
    Some(key.trim().to_owned()).filter(|k| !k.is_empty())
}

pub fn forget_key() -> io::Result<()> {
    fs::remove_file(key_file())
}

/// Kept apart from the settings, and readable only by you.
pub fn save_key(key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
        bail!("a Freesound key has only letters and numbers");
    }
    let path = key_file();
    fs::create_dir_all(path.parent().context("a file has a folder")?)?;
    if let Err(e) = fs::remove_file(&path)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(key.as_bytes())?;
    Ok(())
}

#[derive(Deserialize, Clone, Debug)]
pub struct Found {
    pub id: u64,
    pub name: String,
    pub username: String,
    #[serde(default)]
    pub license: String,
    pub duration: f32,
    pub url: String,
    previews: Previews,
}

#[derive(Deserialize, Clone, Debug)]
struct Previews {
    #[serde(rename = "preview-hq-ogg")]
    ogg: String,
}

impl Found {
    /// About 192 kbit/s. The original files need a login instead of a key.
    pub fn sound_url(&self) -> &str {
        &self.previews.ogg
    }

    /// What the licence asks of you if you publish something with the sound in it.
    pub fn terms(&self) -> &'static str {
        let l = self.license.to_lowercase();
        if l.contains("zero") || l.contains("commons 0") {
            "Free to use"
        } else if l.contains("noncommercial") || l.contains("by-nc") {
            "Credit the author, not for commercial use"
        } else if l.contains("attribution") || l.contains("/by/") {
            "Credit the author"
        } else {
            "See its page for the licence"
        }
    }

    pub fn credit(&self) -> String {
        format!(
            "\"{}\" by {} on Freesound. {}.",
            self.name,
            self.username,
            self.terms()
        )
    }
}

pub struct Page {
    pub sounds: Vec<Found>,
    pub total: u64,
    pub more: bool,
}

/// Why a search failed. A refused key is its own case: the app then asks for a new one.
pub enum SearchError {
    BadKey,
    Other(anyhow::Error),
}

pub fn search(key: &str, words: &str, page: u32) -> Result<Page, SearchError> {
    #[derive(Deserialize)]
    struct Answer {
        count: u64,
        next: Option<String>,
        results: Vec<Found>,
    }
    let filter = format!("duration:[0 TO {}]", store::MAX_SECONDS);
    let answer = get(FREESOUND)
        .header("Authorization", format!("Token {key}"))
        .query("query", words)
        .query("filter", filter)
        .query("fields", "id,name,username,license,duration,url,previews")
        .query("page_size", "30")
        .query("page", page.to_string())
        .call();
    let read = |mut a: ureq::http::Response<ureq::Body>| a.body_mut().read_json::<Answer>();
    match answer.and_then(read) {
        Ok(a) => Ok(Page {
            sounds: a.results,
            total: a.count,
            more: a.next.is_some(),
        }),
        Err(ureq::Error::StatusCode(401 | 403)) => Err(SearchError::BadKey),
        Err(e) => Err(SearchError::Other(explain(e, "Freesound"))),
    }
}

// ---- MyInstants ----

/// Whether the text is meant as a web address and not as words to search for.
pub fn looks_like_link(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    !t.contains(char::is_whitespace)
        && (t.starts_with("http://") || t.starts_with("https://") || t.contains("myinstants.com/"))
}

/// The address of a sound on MyInstants, tidied up. Nothing for any other address.
pub fn instants_link(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    let https = format!("https://{rest}");
    let path = on_site(&https, "myinstants.com")?;
    let path = path.split(['?', '#']).next()?;
    let is_sound = path.contains("/instant/") || path.starts_with("/media/sounds/");
    (is_sound && !path.contains(char::is_whitespace)).then(|| format!("{INSTANTS}{path}"))
}

/// The page to look for sounds on, in your own browser.
pub fn instants_search(words: &str) -> String {
    if words.trim().is_empty() || looks_like_link(words) {
        return format!("{INSTANTS}/");
    }
    let encoded: String = words
        .trim()
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("{INSTANTS}/en/search/?name={encoded}")
}

/// The name and file address behind a link from `instants_link`.
pub fn instant(link: &str) -> Result<(String, String)> {
    if link.contains("/media/sounds/") {
        return Ok((name_from_address(link), link.into()));
    }
    let mut answer = get(link).call().map_err(|e| explain(e, "MyInstants"))?;
    let page = answer.body_mut().read_to_string()?;
    let file = sound_on_page(&page).context("there is no sound on this page")?;
    let name = title_on_page(&page).unwrap_or_else(|| name_from_address(link));
    Ok((name, file))
}

fn between<'a>(text: &'a str, before: &str, after: &str) -> Option<&'a str> {
    let rest = &text[text.find(before)? + before.len()..];
    Some(&rest[..rest.find(after)?])
}

/// `og:audio` is there for other apps to play a shared link. The page also lists
/// other sounds, so the first file address on it would not be a safe guess.
fn sound_on_page(page: &str) -> Option<String> {
    let url = unescape(between(page, "property=\"og:audio\" content=\"", "\"")?);
    instants_link(&url).filter(|u| u.contains("/media/sounds/"))
}

fn title_on_page(page: &str) -> Option<String> {
    let title = between(page, "id=\"instant-page-title\">", "<")?;
    Some(unescape(title).trim().to_owned()).filter(|t| !t.is_empty())
}

fn unescape(text: &str) -> String {
    let known = [
        ("&#x27;", "'"),
        ("&#39;", "'"),
        ("&quot;", "\""),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"), // last, or "&amp;lt;" would be unpacked twice
    ];
    known
        .iter()
        .fold(text.to_owned(), |t, (from, to)| t.replace(from, to))
}

fn name_from_address(link: &str) -> String {
    let last = link.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let stem = last.rsplit_once('.').map_or(last, |s| s.0);
    let name = stem.replace(['-', '_'], " ").replace("%20", " ");
    if name.is_empty() {
        "Sound".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_myinstants_links_are_accepted() {
        let page = "https://www.myinstants.com/en/instant/dj-airhorn/";
        let ok = |t: &str| assert_eq!(instants_link(t).as_deref(), Some(page), "{t}");
        ok(page);
        ok(" http://myinstants.com/en/instant/dj-airhorn/?utm_source=x#top\n");
        ok("www.myinstants.com/en/instant/dj-airhorn/");
        assert!(instants_link("https://www.myinstants.com/media/sounds/a_1.mp3").is_some());
        for bad in [
            "https://www.myinstants.com/en/search/?name=horn",
            "https://www.myinstants.com.evil.net/en/instant/a/",
            "https://evilmyinstants.com/en/instant/a/",
            "https://evil.net/www.myinstants.com/en/instant/a/",
            "https://evil.net@www.myinstants.com/en/instant/a/",
            "https://evil.net#.myinstants.com/en/instant/a/",
            "file:///media/sounds/a.mp3",
            "air horn",
            "",
        ] {
            assert_eq!(instants_link(bad), None, "{bad}");
        }
    }

    #[test]
    fn links_and_words_are_told_apart() {
        assert!(looks_like_link("https://example.com/a.mp3"));
        assert!(looks_like_link("myinstants.com/en/instant/a/"));
        assert!(!looks_like_link("vine boom"));
        assert!(!looks_like_link("what is https://"));
        assert_eq!(
            instants_search("vine boom ř"),
            "https://www.myinstants.com/en/search/?name=vine%20boom%20%C5%99"
        );
    }

    #[test]
    fn a_sound_page_gives_its_own_sound_and_name() {
        let page = r#"<script>play('/media/sounds/other.mp3')</script>
            <meta property="og:audio" content="https://www.myinstants.com/media/sounds/it.mp3"/>
            <h1 id="instant-page-title">Rock &amp; &#x27;Roll&#x27; </h1>"#;
        let file = "https://www.myinstants.com/media/sounds/it.mp3";
        assert_eq!(sound_on_page(page).as_deref(), Some(file));
        assert_eq!(title_on_page(page).as_deref(), Some("Rock & 'Roll'"));
        let moved = page.replace("https://www.myinstants.com", "https://evil.net");
        assert_eq!(sound_on_page(&moved), None);
        assert_eq!(
            name_from_address("https://x/media/sounds/vine-boom_1.mp3"),
            "vine boom 1"
        );
    }

    #[test]
    fn files_come_only_from_the_two_sites() {
        assert!(on_site("https://cdn.freesound.org/previews/1.ogg", "freesound.org").is_some());
        assert!(on_site("http://cdn.freesound.org/previews/1.ogg", "freesound.org").is_none());
        assert!(on_site("https://notfreesound.org/1.ogg", "freesound.org").is_none());
        assert!(download("https://evil.net/a.mp3", Path::new("/nonexistent/a")).is_err());
    }

    #[test]
    fn licences_are_explained_in_either_form() {
        let with = |license: &str| {
            let json = format!(
                r#"{{"id":1,"name":"Horn","username":"ann","license":"{license}","duration":1.5,
                "url":"https://freesound.org/s/1/","previews":{{"preview-hq-ogg":"x"}}}}"#
            );
            serde_json::from_str::<Found>(&json).unwrap().terms()
        };
        for l in [
            "Creative Commons 0",
            "http://creativecommons.org/publicdomain/zero/1.0/",
        ] {
            assert_eq!(with(l), "Free to use");
        }
        for l in [
            "Attribution",
            "https://creativecommons.org/licenses/by/4.0/",
        ] {
            assert_eq!(with(l), "Credit the author");
        }
        for l in [
            "Attribution NonCommercial",
            "http://creativecommons.org/licenses/by-nc/3.0/",
        ] {
            assert!(with(l).contains("not for commercial"));
        }
    }
}
