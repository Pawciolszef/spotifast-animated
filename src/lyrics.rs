//! Lyrics for the playing track, from a local file, the AMLL TTML database,
//! Spotify or LRCLIB.
//!
//! Words timed one by one come first. The [AMLL TTML
//! database](https://github.com/amll-dev/amll-ttml-db) is a community
//! collection of TTML lyrics, timed by the syllable, filed under Spotify
//! track IDs and read straight from GitHub. Spotify's own transcription,
//! when the playback session is signed in, is timed by the line, so
//! [LRCLIB](https://lrclib.net), which needs no account or key, is asked
//! whether it has the song timed by the word; failing both, LRCLIB's plain
//! or LRC-synced lyrics are used.
//!
//! Matching starts with an exact lookup, then ranks search results. Track
//! length is the strongest signal for distinguishing versions with the same
//! title.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

mod lyricsfile;
pub mod own;
pub mod ttml;

const API: &str = "https://lrclib.net/api";
/// The AMLL TTML database's Spotify folder: `<track id>.ttml` for each song
/// it has, a 404 for the rest.
const TTML_DB: &str =
    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/spotify-lyrics";
/// The whole database: `metadata/raw-lyrics-index.jsonl` names every song in
/// it, those filed under Apple Music, NetEase or QQ IDs only included, and
/// `raw-lyrics/<file>` holds each one's TTML.
const TTML_DB_ROOT: &str =
    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main";
/// How long the downloaded index of the database is used before it is
/// fetched again.
const TTML_INDEX_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// The index is under two megabytes; this leaves it room to grow.
const TTML_INDEX_MAX_BYTES: usize = 32 * 1024 * 1024;
/// How many songs of the same name are tried before giving up.
const TTML_NAME_CANDIDATES: usize = 4;
/// A word-timed LRCLIB record this far from the playing track's length is
/// timed for another recording: a word lands visibly early or late.
const MAX_WORD_DRIFT_SECS: f64 = 3.0;
/// Lyrics do not change; a cached answer is good for this long.
const CACHE_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A cached "Spotify has none" is good for this long: it may be wrong, and
/// costs a look at LRCLIB every time.
const NONE_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A candidate this far from the playing track's length is another
/// recording, however well the names match.
const MAX_DRIFT_SECS: f64 = 30.0;
/// LRCLIB answers about one request a second and says how long to wait.
/// A search right after a missed exact lookup often lands in that second.
const RATE_LIMIT_RETRIES: u32 = 3;
const SERVICE_RETRIES: u32 = 1;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(20);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Any longer and the song may have moved on; the error shows instead,
/// and a click on it asks again.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(5);

/// Track metadata used for lyrics lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration_ms: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// When the line starts; `None` in lyrics that carry no timing.
    pub at_ms: Option<u32>,
    pub text: String,
    /// Each word, or each syllable, with its own timing, when the source
    /// times them. Joined, their texts are `text`. Empty for lyrics timed by
    /// the line, so answers cached before words existed still read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
    /// Background vocals sung over the line, timed the same way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<Word>,
    /// When the line ends, when the source says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u32>,
    /// Sung by the other voice of a duet, set against the far side.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opposite: bool,
}

/// A word or a syllable of a line, and when it is sung. A syllable carries
/// no space; the space after a word belongs to the word's text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
}

impl Word {
    /// How far the word is sung at `position_ms`: 0 before it starts, 1
    /// once it has ended, and the share of its length in between, so it
    /// fills as smoothly as it is sung.
    pub fn progress(&self, position_ms: u32) -> f32 {
        if position_ms < self.start_ms {
            return 0.0;
        }
        if position_ms >= self.end_ms || self.end_ms <= self.start_ms {
            return 1.0;
        }
        (position_ms - self.start_ms) as f32 / (self.end_ms - self.start_ms) as f32
    }

    /// Whether the word can fill letter by letter: more than one letter, in
    /// a script whose letters stand apart. Letters that combine would be
    /// shaped wrong drawn in two colours, so such a word fills as a whole.
    pub fn fills_by_letter(&self) -> bool {
        let text = self.text.trim_end();
        text.chars().nth(1).is_some()
            && text
                .chars()
                .all(|c| u32::from(c) < 0x0530 && !('\u{300}'..='\u{36f}').contains(&c))
    }
}

impl Line {
    fn plain(at_ms: Option<u32>, text: String) -> Self {
        Self {
            at_ms,
            text,
            ..Self::default()
        }
    }

    /// A line built from its timed words, starting with the first of them
    /// unless the source says otherwise.
    fn from_words(at_ms: Option<u32>, words: Vec<Word>, background: Vec<Word>) -> Option<Self> {
        let text: String = words.iter().map(|word| word.text.as_str()).collect();
        let text = text.trim().to_string();
        if text.is_empty() {
            return None;
        }
        let at_ms = at_ms.or_else(|| words.first().map(|word| word.start_ms))?;
        Some(Self {
            at_ms: Some(at_ms),
            text,
            words,
            background,
            ..Self::default()
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    /// Every line has a time, so the panel can follow the song.
    pub synced: bool,
    /// The database knows there are no words.
    pub instrumental: bool,
}

impl Lyrics {
    /// The line being sung at `position_ms`, or `None` before the first one
    /// starts and for lyrics without timing.
    pub fn active_line(&self, position_ms: u32) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let started = self
            .lines
            .partition_point(|line| line.at_ms.is_some_and(|at| at <= position_ms));
        started.checked_sub(1)
    }

    /// These lyrics with word timing kept only when it is real. A source
    /// that times each line as one span is timed by the line, whatever its
    /// format says: shown word by word, each line would sweep across as if
    /// sung that way. Such lyrics light up a line at a time instead. Real
    /// word timing has lines of more than one timed word.
    pub fn without_fake_words(mut self) -> Self {
        if !self.timed_by_word() {
            for line in &mut self.lines {
                line.words.clear();
            }
        }
        self
    }

    /// Whether the words are really timed one by one: some line has more
    /// than one timed word.
    pub fn timed_by_word(&self) -> bool {
        self.synced
            && self.lines.iter().any(|line| {
                line.words
                    .iter()
                    .filter(|word| !word.text.trim().is_empty())
                    .count()
                    > 1
            })
    }

    /// These lyrics timed by the line only, so each line lights up as a
    /// whole. A line still ends with its last word, and keeps its backing
    /// vocals, as one piece with no length of its own.
    pub fn by_line(mut self) -> Self {
        for line in &mut self.lines {
            let last = line
                .words
                .iter()
                .chain(&line.background)
                .map(|word| word.end_ms)
                .max();
            line.end_ms = line.end_ms.or(last);
            line.words.clear();
            if !line.background.is_empty() {
                let at = line.at_ms.unwrap_or_default();
                let text = line
                    .background
                    .iter()
                    .map(|word| word.text.as_str())
                    .collect();
                line.background = vec![Word {
                    start_ms: at,
                    end_ms: at,
                    text,
                }];
            }
        }
        self
    }

    /// These lyrics with their timed lines in the order they are sung, and
    /// each line's words too. A source that lists a duet by singer, or a
    /// line after one it overlaps, would otherwise send the sung line back
    /// and forth: the sung line is found by its start among the others.
    pub fn in_order(mut self) -> Self {
        if self.synced {
            self.lines.sort_by_key(|line| line.at_ms);
            for line in &mut self.lines {
                line.words.sort_by_key(|word| word.start_ms);
                line.background.sort_by_key(|word| word.start_ms);
            }
        }
        self
    }

    /// Whether any line carries timed words.
    pub fn has_words(&self) -> bool {
        self.synced && self.lines.iter().any(|line| !line.words.is_empty())
    }

    /// Whether a word of the sung line is being sung at `position_ms`, so
    /// the view moves every frame.
    pub fn singing(&self, position_ms: u32) -> bool {
        self.active_line(position_ms)
            .map(|at| &self.lines[at])
            .is_some_and(|line| {
                line.words
                    .iter()
                    .chain(&line.background)
                    .any(|word| word.start_ms <= position_ms && position_ms < word.end_ms)
            })
    }

    /// When, after `position_ms`, the picture next changes: a line or one of
    /// the sung line's words starts. The view waits for it rather than
    /// drawing every frame.
    pub fn next_change(&self, position_ms: u32) -> Option<u32> {
        if !self.synced {
            return None;
        }
        let next_line = self.lines[self.active_line(position_ms).map_or(0, |at| at + 1)..]
            .iter()
            .filter_map(|line| line.at_ms)
            .find(|at| *at > position_ms);
        let next_word = self
            .active_line(position_ms)
            .map(|at| &self.lines[at])
            .into_iter()
            .flat_map(|line| line.words.iter().chain(&line.background))
            .map(|word| word.start_ms)
            .filter(|at| *at > position_ms)
            .min();
        match (next_line, next_word) {
            (Some(line), Some(word)) => Some(line.min(word)),
            (line, word) => line.or(word),
        }
    }
}

/// The ID of a `spotify:track:` URI, only when it has the shape of one: it
/// names cache files and goes into request paths, so anything else, a `/`
/// or `..` included, is refused rather than used.
pub fn spotify_track_id(uri: &str) -> Option<&str> {
    let id = uri.strip_prefix("spotify:track:")?;
    (id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())).then_some(id)
}

/// Parses Spotify's `color-lyrics` response.
pub fn from_spotify(json: &serde_json::Value) -> Option<Lyrics> {
    let lyrics = json.get("lyrics")?;
    let synced = lyrics.get("syncType").and_then(|value| value.as_str()) == Some("LINE_SYNCED");
    let lines: Vec<Line> = lyrics
        .get("lines")?
        .as_array()?
        .iter()
        .filter_map(|line| {
            let text = line.get("words")?.as_str()?.trim();
            if text.is_empty() || text == "\u{266a}" {
                return None;
            }
            let at_ms = line
                .get("startTimeMs")
                .and_then(|value| {
                    value
                        .as_str()
                        .and_then(|text| text.parse().ok())
                        .or_else(|| value.as_u64().and_then(|n| u32::try_from(n).ok()))
                })
                .filter(|_| synced);
            Some(Line::plain(at_ms, text.to_string()))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let synced = synced && lines.iter().all(|line| line.at_ms.is_some());
    Some(Lyrics {
        lines,
        synced,
        instrumental: false,
    })
}

/// The cached answer at `path`, while it is fresh.
pub fn cached(path: &Path) -> Option<Option<Lyrics>> {
    let answer = read_cache(&path.to_path_buf())?;
    if answer.is_none() && older_than(path, NONE_LIFETIME) {
        return None;
    }
    Some(answer)
}

/// Whether the file at `path` was written over `age` ago.
fn older_than(path: &Path, age: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_none_or(|elapsed| elapsed > age)
}

/// Remember an answer at `path`, `None` included.
pub fn store(path: &Path, found: &Option<Lyrics>) {
    write_cache(path, found);
}

/// A previously found transcription still helps during an outage. An old
/// negative answer must never turn a failed request into "no lyrics".
pub fn previously_found(path: &Path) -> Option<Lyrics> {
    read_cache_contents(path).flatten()
}

/// Fetches lyrics for `query`, using the disk cache when available.
pub async fn fetch(
    http: &reqwest::Client,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    fetch_from(http, API, cache_dir, query).await
}

async fn fetch_from(
    http: &reqwest::Client,
    api: &str,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    let cache_path = cache_dir.join(format!("{}.json", cache_key(query)));
    if let Some(cached) = read_cache(&cache_path) {
        return Ok(cached);
    }
    let result = tokio::time::timeout(LOOKUP_TIMEOUT, lookup(http, api, query))
        .await
        .context("lyrics service did not respond in time")
        .and_then(|result| result);
    let found = match result {
        Ok(found) => found,
        Err(error) => return previously_found(&cache_path).map(Some).ok_or(error),
    };
    write_cache(&cache_path, &found);
    Ok(found)
}

/// Word-timed lyrics for a Spotify track from the AMLL TTML database, using
/// the disk cache when available. `track_id` comes from
/// [`spotify_track_id`], so it is safe in a path and a URL.
pub async fn fetch_ttml_db(
    http: &reqwest::Client,
    cache_dir: &Path,
    track_id: &str,
) -> Result<Option<Lyrics>> {
    fetch_ttml_db_from(http, TTML_DB, cache_dir, track_id).await
}

async fn fetch_ttml_db_from(
    http: &reqwest::Client,
    base: &str,
    cache_dir: &Path,
    track_id: &str,
) -> Result<Option<Lyrics>> {
    let cache_path = cache_dir.join(format!("ttml-db-{track_id}.json"));
    // The database grows, so a "none" is asked again after a week.
    if let Some(cached) = cached(&cache_path) {
        return Ok(cached);
    }
    let result = tokio::time::timeout(LOOKUP_TIMEOUT, ttml_db_lookup(http, base, track_id))
        .await
        .context("the TTML lyrics database did not respond in time")
        .and_then(|result| result);
    let found = match result {
        Ok(found) => found,
        Err(error) => return previously_found(&cache_path).map(Some).ok_or(error),
    };
    write_cache(&cache_path, &found);
    Ok(found)
}

async fn ttml_db_lookup(
    http: &reqwest::Client,
    base: &str,
    track_id: &str,
) -> Result<Option<Lyrics>> {
    let text = download(http, &format!("{base}/{track_id}.ttml"), ttml::MAX_BYTES).await?;
    Ok(text
        .and_then(|text| ttml::parse(&text))
        .filter(|lyrics| lyrics.synced))
}

/// The text at `url`, or `None` when it is missing or larger than `limit`.
async fn download(http: &reqwest::Client, url: &str, limit: usize) -> Result<Option<String>> {
    let mut response = http
        .get(url)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot reach the TTML lyrics database")?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        anyhow::bail!("the TTML lyrics database answered {status}");
    }
    // Read no more than a document could hold.
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Ok(None);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)
        .context("the TTML lyrics database stopped answering")?
    {
        if body.len() + chunk.len() > limit {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8(body).ok())
}

/// One song in the database's index, as much of it as a name match needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct IndexEntry {
    titles: Vec<String>,
    artists: Vec<String>,
    file: String,
}

/// Word-timed lyrics from the AMLL TTML database found by the song's title
/// and artist, for the songs it files under another service's ID: many were
/// transcribed from Apple Music, NetEase or QQ Music. Only lyrics that end
/// within the playing track's length are kept.
pub async fn fetch_ttml_db_by_name(
    http: &reqwest::Client,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    fetch_ttml_db_by_name_from(http, TTML_DB_ROOT, cache_dir, query).await
}

async fn fetch_ttml_db_by_name_from(
    http: &reqwest::Client,
    root: &str,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    let cache_path = cache_dir.join(format!("ttml-db-name-{}.json", cache_key(query)));
    if let Some(cached) = cached(&cache_path) {
        return Ok(cached);
    }
    let result = tokio::time::timeout(LOOKUP_TIMEOUT, async {
        let index = ttml_index(http, root, cache_dir).await?;
        for entry in name_matches(&index, query)
            .into_iter()
            .take(TTML_NAME_CANDIDATES)
        {
            let url = format!("{root}/raw-lyrics/{}", entry.file);
            let Some(text) = download(http, &url, ttml::MAX_BYTES).await? else {
                continue;
            };
            if let Some(lyrics) = ttml::parse(&text).filter(|lyrics| lyrics.synced)
                && fits_length(&lyrics, query.duration_ms)
            {
                return Ok(Some(lyrics));
            }
        }
        Ok(None)
    })
    .await
    .context("the TTML lyrics database did not respond in time")
    .and_then(|result| result);
    let found = match result {
        Ok(found) => found,
        Err(error) => return previously_found(&cache_path).map(Some).ok_or(error),
    };
    write_cache(&cache_path, &found);
    Ok(found)
}

/// Whether timed lyrics could belong to a track `duration_ms` long: the
/// last word ends before the track does, give or take a few seconds.
fn fits_length(lyrics: &Lyrics, duration_ms: u32) -> bool {
    if duration_ms == 0 {
        return true;
    }
    let last = lyrics
        .lines
        .iter()
        .flat_map(|line| {
            line.words
                .iter()
                .chain(&line.background)
                .map(|word| word.end_ms)
                .chain(line.at_ms)
        })
        .max()
        .unwrap_or(0);
    // A shorter cut ends before the last word; a longer one, an extended
    // mix, sings its last word minutes before it ends.
    last <= duration_ms.saturating_add(3_000) && last.saturating_add(120_000) >= duration_ms
}

/// Index entries whose title and artist match `query`, best first.
fn name_matches<'a>(index: &'a [IndexEntry], query: &Query) -> Vec<&'a IndexEntry> {
    let title = normalize(&clean_title(&query.title));
    let artist = clean_artist(&query.artist);
    if title.is_empty() || artist.is_empty() {
        return Vec::new();
    }
    index
        .iter()
        .filter(|entry| {
            entry
                .titles
                .iter()
                .any(|name| normalize(&clean_title(name)) == title)
                && entry.artists.iter().any(|name| {
                    name.split(['/', ',', '&', '\u{3001}'])
                        .any(|part| loose_match(part.trim(), &artist))
                })
        })
        .collect()
}

/// The database's index, from the disk while it is under a week old, from
/// GitHub otherwise; an old copy still serves when GitHub cannot be reached.
async fn ttml_index(
    http: &reqwest::Client,
    root: &str,
    cache_dir: &Path,
) -> Result<Vec<IndexEntry>> {
    let path = cache_dir.join("ttml-db-index.json");
    let stored =
        || -> Option<Vec<IndexEntry>> { serde_json::from_slice(&std::fs::read(&path).ok()?).ok() };
    if !older_than(&path, TTML_INDEX_LIFETIME)
        && let Some(index) = stored()
    {
        return Ok(index);
    }
    let url = format!("{root}/metadata/raw-lyrics-index.jsonl");
    let text = match download(http, &url, TTML_INDEX_MAX_BYTES).await {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(stored().unwrap_or_default()),
        Err(error) => return stored().ok_or(error),
    };
    let index = read_index(&text);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(&index) {
        let _ = std::fs::write(&path, bytes);
    }
    Ok(index)
}

/// The entries of `raw-lyrics-index.jsonl`, skipping any line that does not
/// read or names a file that could leave the `raw-lyrics` folder.
fn read_index(text: &str) -> Vec<IndexEntry> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        metadata: Vec<(String, Vec<String>)>,
        raw_lyric_file: String,
    }
    text.lines()
        .filter_map(|line| serde_json::from_str::<Row>(line).ok())
        .filter(|row| {
            let file = &row.raw_lyric_file;
            file.ends_with(".ttml")
                && !file.contains("..")
                && file
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.')
        })
        .map(|row| {
            let values = |key: &str| -> Vec<String> {
                row.metadata
                    .iter()
                    .filter(|(name, _)| name == key)
                    .flat_map(|(_, values)| values.iter().cloned())
                    .collect()
            };
            IndexEntry {
                titles: values("musicName"),
                artists: values("artists"),
                file: row.raw_lyric_file,
            }
        })
        .filter(|entry| !entry.titles.is_empty() && !entry.artists.is_empty())
        .collect()
}

/// LRCLIB's lyrics for `query` only when they are timed word by word and
/// for this recording, using the disk cache when available. For a song
/// whose lyrics already came, timed by the line, from Spotify.
pub async fn fetch_words(
    http: &reqwest::Client,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    fetch_words_from(http, API, cache_dir, query).await
}

async fn fetch_words_from(
    http: &reqwest::Client,
    api: &str,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    let cache_path = cache_dir.join(format!("words-{}.json", cache_key(query)));
    if let Some(cached) = cached(&cache_path) {
        return Ok(cached);
    }
    let result = tokio::time::timeout(LOOKUP_TIMEOUT, words_lookup(http, api, query))
        .await
        .context("lyrics service did not respond in time")
        .and_then(|result| result);
    let found = match result {
        Ok(found) => found,
        Err(error) => return previously_found(&cache_path).map(Some).ok_or(error),
    };
    write_cache(&cache_path, &found);
    Ok(found)
}

/// The exact lookup, then a search, each kept only when word-timed and
/// within a few seconds of the playing track.
async fn words_lookup(http: &reqwest::Client, api: &str, query: &Query) -> Result<Option<Lyrics>> {
    let title = clean_title(&query.title);
    let artist = clean_artist(&query.artist);
    if title.is_empty() || artist.is_empty() || query.duration_ms == 0 {
        return Ok(None);
    }
    let duration = (query.duration_ms / 1000).to_string();
    let mut exact = vec![
        ("artist_name", artist.as_str()),
        ("track_name", title.as_str()),
        ("duration", duration.as_str()),
    ];
    if !query.album.trim().is_empty() {
        exact.push(("album_name", query.album.trim()));
    }
    let fits = |record: &Record| {
        record.duration.is_some_and(|seconds| {
            (seconds - f64::from(query.duration_ms) / 1000.0).abs() <= MAX_WORD_DRIFT_SECS
        })
    };
    if let Some(record) = get_from::<Record>(http, api, "/get", &exact).await?
        && fits(&record)
        && let Some(lines) = record.word_lines()
    {
        return Ok(Some(Lyrics {
            lines,
            synced: true,
            instrumental: false,
        }));
    }
    let candidates = get_from::<Vec<Record>>(
        http,
        api,
        "/search",
        &[
            ("artist_name", artist.as_str()),
            ("track_name", title.as_str()),
        ],
    )
    .await?
    .unwrap_or_default();
    let timed = candidates
        .into_iter()
        .filter(|record| record.has_word_sync && fits(record))
        .collect();
    Ok(pick(timed, query)
        .and_then(|record| record.word_lines())
        .map(|lines| Lyrics {
            lines,
            synced: true,
            instrumental: false,
        }))
}

async fn lookup(http: &reqwest::Client, api: &str, query: &Query) -> Result<Option<Lyrics>> {
    let title = clean_title(&query.title);
    let artist = clean_artist(&query.artist);
    if title.is_empty() || artist.is_empty() {
        return Ok(None);
    }
    let duration = (query.duration_ms / 1000).to_string();
    let mut exact = vec![
        ("artist_name", artist.as_str()),
        ("track_name", title.as_str()),
    ];
    if !query.album.trim().is_empty() {
        exact.push(("album_name", query.album.trim()));
    }
    if query.duration_ms > 0 {
        exact.push(("duration", duration.as_str()));
    }
    let exact_error = match get_from::<Record>(http, api, "/get", &exact).await {
        Ok(Some(record)) => {
            if let Some(lyrics) = record.lyrics() {
                return Ok(Some(lyrics));
            }
            None
        }
        Ok(None) => None,
        Err(error) => {
            // LRCLIB's exact lookup and search can fail independently. A
            // transient exact failure is not proof that search has no lyrics.
            let Some(wait) = search_after(&error) else {
                return Err(error);
            };
            tokio::time::sleep(wait).await;
            Some(error)
        }
    };
    let candidates = get_from::<Vec<Record>>(
        http,
        api,
        "/search",
        &[
            ("artist_name", artist.as_str()),
            ("track_name", title.as_str()),
        ],
    )
    .await?
    .unwrap_or_default();
    let found = pick(candidates, query).and_then(|record| record.lyrics());
    match (found, exact_error) {
        (None, Some(error)) => Err(error),
        (found, _) => Ok(found),
    }
}

#[derive(Debug)]
struct RequestFailure {
    status: reqwest::StatusCode,
    wait: Duration,
}

impl std::fmt::Display for RequestFailure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "LRCLIB answered {}", self.status)
    }
}

impl std::error::Error for RequestFailure {}

fn service_busy(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 502..=504)
}

fn search_after(error: &anyhow::Error) -> Option<Duration> {
    if let Some(failure) = error.downcast_ref::<RequestFailure>() {
        return (service_busy(failure.status) && failure.wait <= MAX_RETRY_AFTER)
            .then_some(failure.wait);
    }
    error
        .downcast_ref::<reqwest::Error>()
        .filter(|error| error.is_connect() || error.is_timeout())
        .map(|_| Duration::from_secs(1))
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Duration {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .map_or(Duration::from_secs(1), |value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .map_or(Duration::MAX, Duration::from_secs)
        })
}

/// One LRCLIB request. A 404 is "nobody has transcribed this" and a 400 is
/// "that is not a question I can answer"; neither is a fault worth showing.
/// Retry short overloads, but stop when the requested wait exceeds our
/// budget. Never shorten Retry-After, including an unparsed HTTP date.
async fn get_from<T: DeserializeOwned>(
    http: &reqwest::Client,
    api: &str,
    path: &str,
    params: &[(&str, &str)],
) -> Result<Option<T>> {
    let mut attempt = 0;
    let response = loop {
        let response = http
            .get(format!("{api}{path}"))
            .query(params)
            .header("Accept", "application/json")
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("cannot reach LRCLIB")?;
        let retries = if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            RATE_LIMIT_RETRIES
        } else if service_busy(response.status()) {
            SERVICE_RETRIES
        } else {
            0
        };
        let wait = retry_after(response.headers());
        if attempt >= retries || wait > MAX_RETRY_AFTER {
            break response;
        }
        attempt += 1;
        tokio::time::sleep(wait).await;
    };
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::BAD_REQUEST {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(RequestFailure {
            status,
            wait: retry_after(response.headers()),
        }
        .into());
    }
    Ok(Some(
        response
            .json()
            .await
            .context("unexpected answer from LRCLIB")?,
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    track_name: String,
    artist_name: String,
    duration: Option<f64>,
    instrumental: bool,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
    /// LRCLIB's own document for the record, with word timings when
    /// `has_word_sync` says so.
    lyricsfile: Option<String>,
    has_word_sync: bool,
}

impl Record {
    /// The record's lines with their words, when LRCLIB times it word by
    /// word and its Lyricsfile reads whole.
    fn word_lines(&self) -> Option<Vec<Line>> {
        if !self.has_word_sync {
            return None;
        }
        let lines = lyricsfile::parse(self.lyricsfile.as_deref()?)?;
        lines
            .iter()
            .any(|line| !line.words.is_empty())
            .then_some(lines)
    }

    fn synced(&self) -> Option<&str> {
        self.synced_lyrics
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }

    fn plain(&self) -> Option<&str> {
        self.plain_lyrics
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }

    fn lyrics(&self) -> Option<Lyrics> {
        if self.instrumental {
            return Some(Lyrics {
                instrumental: true,
                ..Lyrics::default()
            });
        }
        if let Some(lines) = self.word_lines() {
            return Some(Lyrics {
                lines,
                synced: true,
                instrumental: false,
            });
        }
        if let Some(synced) = self.synced() {
            let lines = parse_lrc(synced);
            if !lines.is_empty() {
                return Some(Lyrics {
                    lines,
                    synced: true,
                    instrumental: false,
                });
            }
        }
        let plain = self.plain()?;
        Some(Lyrics {
            lines: plain
                .lines()
                .map(|line| Line::plain(None, line.trim_end().to_string()))
                .collect(),
            synced: false,
            instrumental: false,
        })
    }
}

/// How well a search result fits what is playing; `None` rules it out.
fn score(record: &Record, query: &Query) -> Option<i64> {
    if !loose_match(&record.track_name, &clean_title(&query.title)) {
        return None;
    }
    let mut score = 0;
    if loose_match(&record.artist_name, &clean_artist(&query.artist)) {
        score += 1000;
    }
    if query.duration_ms > 0
        && let Some(duration) = record.duration.filter(|duration| *duration > 0.0)
    {
        let drift = (duration - f64::from(query.duration_ms) / 1000.0).abs();
        if drift > MAX_DRIFT_SECS {
            return None;
        }
        score += ((MAX_DRIFT_SECS - drift) * 10.0) as i64;
    }
    // Timing is the point, so a synced upload wins a tie, and one timed
    // word by word wins over one timed by the line.
    if record.has_word_sync {
        score += 260;
    } else if record.synced().is_some() {
        score += 200;
    } else if record.plain().is_some() {
        score += 50;
    }
    Some(score)
}

fn pick(records: Vec<Record>, query: &Query) -> Option<Record> {
    let mut best: Option<(i64, Record)> = None;
    for record in records {
        let Some(score) = score(&record, query) else {
            continue;
        };
        if best.as_ref().is_none_or(|(held, _)| score > *held) {
            best = Some((score, record));
        }
    }
    best.map(|(_, record)| record)
}

// ---- names ----------------------------------------------------------------

/// Words a title carries in brackets that a lyrics database does not.
const BRACKET_NOISE: &[&str] = &[
    "remaster",
    "remastered",
    "remix",
    "live",
    "acoustic",
    "version",
    "edit",
    "mix",
    "mono",
    "stereo",
    "deluxe",
    "bonus",
    "expanded",
    "explicit",
    "anniversary",
    "feat",
    "featuring",
    "with",
];

/// What a " - " suffix says when it is not part of the title.
const SUFFIX_NOISE: &[&str] = &[
    "remaster",
    "remastered",
    "radio edit",
    "single version",
    "album version",
    "live",
    "mono",
    "stereo",
    "rerecorded",
    "re-recorded",
];

/// Invisible characters that carry no meaning: a zero-width space, the word
/// joiner and the invisible operators, and a byte order mark. Not the
/// zero-width joiner or non-joiner, which hold emoji sequences and Indic
/// and Persian words together.
fn is_disposable(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{feff}')
}

/// Whether `text` contains `phrase` as whole words, case-insensitively.
fn has_phrase(text: &str, phrase: &str) -> bool {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|word| !word.is_empty())
        .map(|word| word.trim_matches('-').to_string())
        .collect();
    let wanted: Vec<&str> = phrase.split(' ').collect();
    words
        .windows(wanted.len())
        .any(|window| window.iter().zip(&wanted).all(|(a, b)| a == b))
}

/// Strips what a player adds to a title and a database leaves out:
/// "(Remastered 2011)", " - Live at Wembley", "feat. Someone".
pub fn clean_title(title: &str) -> String {
    let original: String = title.chars().filter(|c| !is_disposable(*c)).collect();
    let mut cleaned = String::with_capacity(original.len());
    let mut rest = original.as_str();
    while let Some(open) = rest.find(['(', '[']) {
        let closer = if rest[open..].starts_with('(') {
            ')'
        } else {
            ']'
        };
        let Some(close) = rest[open..].find(closer) else {
            break;
        };
        let inner = &rest[open + 1..open + close];
        let noisy = BRACKET_NOISE.iter().any(|word| has_phrase(inner, word));
        if noisy {
            cleaned.push_str(rest[..open].trim_end());
        } else {
            cleaned.push_str(&rest[..open + close + 1]);
        }
        rest = &rest[open + close + 1..];
    }
    cleaned.push_str(rest);
    let mut cleaned = cleaned.trim().to_string();
    // " - Remastered 2009" and friends, from the first dash whose tail is
    // noise; a dash inside a real title stays.
    let mut cut = None;
    for (index, _) in cleaned.match_indices(" - ") {
        let tail = &cleaned[index + 3..];
        if SUFFIX_NOISE.iter().any(|phrase| has_phrase(tail, phrase))
            || tail
                .split_whitespace()
                .next()
                .is_some_and(|word| word.len() == 4 && word.chars().all(|c| c.is_ascii_digit()))
                && has_phrase(tail, "version")
        {
            cut = Some(index);
            break;
        }
    }
    if let Some(index) = cut {
        cleaned.truncate(index);
    }
    let cleaned = strip_featuring(cleaned.trim());
    if cleaned.is_empty() {
        original.trim().to_string()
    } else {
        cleaned
    }
}

/// Everything from a standalone "feat", "ft", or "featuring" on.
fn strip_featuring(text: &str) -> String {
    // The marker is looked for in a lower-cased copy and the cut is made in
    // `text`, and lower casing does not preserve length: Turkish 'İ' becomes
    // two characters and one byte longer, capital sharp s one byte shorter.
    // An offset measured in the copy therefore means somewhere else in the
    // title -- letters kept that should have gone, or, when it lands inside a
    // character, a panic. `starts` carries every offset in the copy back to
    // the same place in `text`, so no offset is ever used in the string it
    // was not measured in.
    let mut lower = String::with_capacity(text.len());
    let mut starts: Vec<usize> = Vec::with_capacity(text.len() + 1);
    for (at, character) in text.char_indices() {
        for lowered in character.to_lowercase() {
            for _ in 0..lowered.len_utf8() {
                starts.push(at);
            }
            lower.push(lowered);
        }
    }
    starts.push(text.len());
    let mut cut = None;
    for marker in ["featuring", "feat", "ft"] {
        let mut from = 0;
        while let Some(found) = lower[from..].find(marker) {
            let start = from + found;
            let end = start + marker.len();
            let before = lower[..start].trim_end_matches(['-', '(']).trim_end();
            let preceded = before.len() < start && !before.is_empty();
            let followed = lower[end..]
                .strip_prefix('.')
                .unwrap_or(&lower[end..])
                .starts_with(' ');
            if preceded && followed {
                let at = before.len();
                cut = Some(cut.map_or(at, |held: usize| held.min(at)));
                break;
            }
            from = end;
        }
    }
    match cut {
        Some(at) => text[..starts[at]].trim().to_string(),
        None => text.trim().to_string(),
    }
}

/// Players report collaborations in ways a database does not file them, and
/// LRCLIB itself sometimes stores "TOOL;Tool" for one artist.
pub fn clean_artist(artist: &str) -> String {
    let original: String = artist.chars().filter(|c| !is_disposable(*c)).collect();
    let cleaned = strip_featuring(&original);
    let cleaned = cleaned.split(';').next().unwrap_or_default().trim();
    if cleaned.is_empty() {
        original.trim().to_string()
    } else {
        cleaned.to_string()
    }
}

/// Lowercase, accents folded, punctuation gone, one space between words.
fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        let folded = fold(c);
        if folded == '\'' || folded == '’' || folded == '`' {
            continue;
        }
        if folded == '&' {
            for word in [' ', 'a', 'n', 'd', ' '] {
                push_normalized(&mut out, &mut space, word);
            }
            continue;
        }
        push_normalized(&mut out, &mut space, folded);
    }
    out.trim().to_string()
}

fn push_normalized(out: &mut String, space: &mut bool, c: char) {
    if c.is_alphanumeric() {
        out.extend(c.to_lowercase());
        *space = false;
    } else if !*space {
        out.push(' ');
        *space = true;
    }
}

/// The plain letter behind the Latin accents titles most often carry.
fn fold(c: char) -> char {
    match c {
        'À'..='Å' | 'à'..='å' => 'a',
        'Ç' | 'ç' => 'c',
        'È'..='Ë' | 'è'..='ë' => 'e',
        'Ì'..='Ï' | 'ì'..='ï' => 'i',
        'Ñ' | 'ñ' => 'n',
        'Ò'..='Ö' | 'Ø' | 'ò'..='ö' | 'ø' => 'o',
        'Ù'..='Ü' | 'ù'..='ü' => 'u',
        'Ý' | 'ý' | 'ÿ' => 'y',
        'ß' => 's',
        _ => c,
    }
}

fn loose_match(left: &str, right: &str) -> bool {
    let a = normalize(left);
    let b = normalize(right);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b || a.contains(&b) || b.contains(&a)
}

/// Lyrics from text a file holds: timed when its lines carry LRC stamps,
/// plain lines otherwise. `None` for text without words.
pub fn from_text(text: &str) -> Option<Lyrics> {
    if text.trim().is_empty() {
        return None;
    }
    let timed = parse_lrc(text);
    if !timed.is_empty() {
        return Some(Lyrics {
            lines: timed,
            synced: true,
            instrumental: false,
        });
    }
    Some(Lyrics {
        lines: text
            .trim()
            .lines()
            .map(|line| Line::plain(None, line.trim_end().to_string()))
            .collect(),
        synced: false,
        instrumental: false,
    })
}

// ---- LRC ------------------------------------------------------------------

/// Parses `[mm:ss.xx]` lines. A line may open with several stamps when the
/// same words repeat; tags such as `[ar:...]` carry no digits and are
/// skipped. The result is sorted by time.
pub fn parse_lrc(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim_start();
        let mut times = Vec::new();
        while let Some(stamp) = leading_stamp(rest) {
            times.push(stamp.0);
            rest = &rest[stamp.1..];
        }
        if times.is_empty() {
            continue;
        }
        let body = rest.trim();
        // Enhanced LRC times each word with an inline `<mm:ss.xx>`; a line
        // that repeats under several stamps cannot carry one set of them.
        if let [at_ms] = times[..]
            && let Some(words) = enhanced_words(body)
            && let Some(line) = Line::from_words(Some(at_ms), words, Vec::new())
        {
            lines.push(line);
            continue;
        }
        let body = strip_word_stamps(body);
        for at_ms in times {
            lines.push(Line::plain(Some(at_ms), body.clone()));
        }
    }
    lines.sort_by_key(|line| line.at_ms);
    lines
}

/// The words of an Enhanced LRC line, each starting at the `<mm:ss.xx>`
/// before it and ending at the next. `None` for a line without them.
fn enhanced_words(body: &str) -> Option<Vec<Word>> {
    let mut words: Vec<Word> = Vec::new();
    // Text ahead of every stamp has no time of its own: it is sung with the
    // first timed word.
    let mut head = String::new();
    let mut pending: Option<u32> = None;
    let mut seen = false;
    let mut rest = body;
    while !rest.is_empty() {
        if let Some((at_ms, length)) = stamp_in(rest, '<', '>') {
            seen = true;
            if let Some(last) = words.last_mut()
                && last.end_ms == last.start_ms
            {
                last.end_ms = at_ms.max(last.start_ms);
            }
            pending = Some(at_ms);
            rest = &rest[length..];
            continue;
        }
        let end = until_next_angle(rest);
        let text = &rest[..end];
        rest = &rest[end..];
        match (pending.take(), words.last_mut()) {
            (Some(start_ms), _) => {
                let mut text_of_word = std::mem::take(&mut head);
                text_of_word.push_str(text);
                words.push(Word {
                    start_ms,
                    end_ms: start_ms,
                    text: text_of_word,
                });
            }
            (None, Some(last)) => last.text.push_str(text),
            (None, None) => head.push_str(text),
        }
    }
    words.retain(|word| !word.text.is_empty());
    (seen && !words.is_empty()).then_some(words)
}

/// `body` without its inline word stamps.
fn strip_word_stamps(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while !rest.is_empty() {
        if let Some((_, length)) = stamp_in(rest, '<', '>') {
            rest = &rest[length..];
            continue;
        }
        let end = until_next_angle(rest);
        out.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    out.trim().to_string()
}

/// How far `text` runs before the next `<` after its first character, so a
/// `<` that opens no stamp is kept as text and the scan always moves on.
fn until_next_angle(text: &str) -> usize {
    text.char_indices()
        .skip(1)
        .find(|(_, c)| *c == '<')
        .map_or(text.len(), |(at, _)| at)
}

/// A timestamp at the head of `text`: its milliseconds and its length.
fn leading_stamp(text: &str) -> Option<(u32, usize)> {
    stamp_in(text, '[', ']')
}

/// A `mm:ss.xx` stamp between `open` and `close` at the head of `text`: its
/// milliseconds and its length with the brackets.
fn stamp_in(text: &str, open: char, close: char) -> Option<(u32, usize)> {
    let inner = text.strip_prefix(open)?;
    let end = inner.find(close)?;
    let stamp = &inner[..end];
    let (minutes, seconds) = stamp.split_once(':')?;
    let (seconds, fraction) = match seconds.find(['.', ':']) {
        Some(dot) => (&seconds[..dot], Some(&seconds[dot + 1..])),
        None => (seconds, None),
    };
    let minutes: u32 = minutes.parse().ok()?;
    let seconds: u32 = seconds.parse().ok()?;
    let fraction_ms = match fraction {
        Some(digits) if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) => {
            let value: u32 = digits.chars().take(3).collect::<String>().parse().ok()?;
            value * 10u32.pow(3u32.saturating_sub(digits.len().min(3) as u32))
        }
        Some(_) => return None,
        None => 0,
    };
    // A stamp no song reaches is not a time, however many digits it has.
    let at_ms = minutes
        .checked_mul(60_000)?
        .checked_add(seconds.checked_mul(1_000)?)?
        .checked_add(fraction_ms)?;
    Some((at_ms, end + 2))
}

// ---- cache ------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Cached {
    found: Option<Lyrics>,
}

fn cache_key(query: &Query) -> String {
    // `words` marks answers read since word timings were: an older one
    // would hide a song's word timing for a month.
    let digest = Sha1::digest(
        format!(
            "words|{}|{}|{}|{}",
            query.artist, query.title, query.album, query.duration_ms
        )
        .as_bytes(),
    );
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_cache(path: &PathBuf) -> Option<Option<Lyrics>> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    if modified.elapsed().unwrap_or(CACHE_LIFETIME) >= CACHE_LIFETIME {
        return None;
    }
    read_cache_contents(path)
}

fn read_cache_contents(path: &Path) -> Option<Option<Lyrics>> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Cached>(&text)
        .ok()
        .map(|cached| cached.found)
}

fn write_cache(path: &Path, found: &Option<Lyrics>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&Cached {
        found: found.clone(),
    }) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn lines_timed_as_one_span_each_light_up_by_the_line() {
        let whole = |at: u32, text: &str| Line {
            at_ms: Some(at),
            text: text.into(),
            words: vec![Word {
                start_ms: at,
                end_ms: at + 900,
                text: text.into(),
            }],
            ..Line::default()
        };
        let lyrics = Lyrics {
            lines: vec![whole(0, "one two"), whole(1_000, "three four")],
            synced: true,
            ..Lyrics::default()
        }
        .without_fake_words();
        assert!(lyrics.lines.iter().all(|line| line.words.is_empty()));
        assert_eq!(lyrics.lines[1].text, "three four");
    }

    #[test]
    fn real_word_timing_stays() {
        let word = |start: u32, text: &str| Word {
            start_ms: start,
            end_ms: start + 200,
            text: text.into(),
        };
        let lyrics = Lyrics {
            lines: vec![Line {
                at_ms: Some(0),
                text: "one two".into(),
                words: vec![word(0, "one "), word(200, "two")],
                ..Line::default()
            }],
            synced: true,
            ..Lyrics::default()
        }
        .without_fake_words();
        assert_eq!(lyrics.lines[0].words.len(), 2);
    }

    #[test]
    fn word_timed_lyrics_can_be_shown_by_the_line() {
        let word = |start: u32, text: &str| Word {
            start_ms: start,
            end_ms: start + 200,
            text: text.into(),
        };
        let lyrics = Lyrics {
            lines: vec![Line {
                at_ms: Some(100),
                text: "one two".into(),
                words: vec![word(100, "one "), word(300, "two")],
                background: vec![word(400, "(oh "), word(600, "oh)")],
                ..Line::default()
            }],
            synced: true,
            ..Lyrics::default()
        };
        assert!(lyrics.timed_by_word());
        let lyrics = lyrics.by_line();
        assert!(lyrics.synced && !lyrics.timed_by_word() && !lyrics.has_words());
        let line = &lyrics.lines[0];
        assert_eq!((line.at_ms, line.end_ms), (Some(100), Some(800)));
        assert_eq!(line.text, "one two");
        assert_eq!(line.background.len(), 1);
        assert_eq!(line.background[0].text, "(oh oh)");
        assert!(!lyrics.singing(450), "nothing moves between lines");
    }

    #[test]
    fn lines_timed_by_the_line_get_no_guessed_words() {
        let lyrics = Lyrics {
            lines: vec![Line::plain(Some(1_000), "ab cd".into())],
            synced: true,
            ..Lyrics::default()
        }
        .without_fake_words();
        assert!(lyrics.lines[0].words.is_empty());
    }
    use super::*;

    /// A local LRCLIB that gives each request, in turn, one of `answers`.
    async fn lrclib(
        answers: Vec<impl Into<String>>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let answers: Vec<String> = answers.into_iter().map(Into::into).collect();
        let server = tokio::spawn(async move {
            let mut paths = Vec::new();
            for answer in answers {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = [0u8; 4096];
                let len = socket.read(&mut bytes).await.unwrap();
                assert!(len > 0);
                paths.push(
                    String::from_utf8_lossy(&bytes[..len])
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .split('?')
                        .next()
                        .unwrap()
                        .to_owned(),
                );
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
            paths
        });
        (format!("http://{address}"), server)
    }

    const LIMITED: &str = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const UNAVAILABLE: &str = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    fn answer(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn outage_query() -> Query {
        Query {
            artist: "Artist".into(),
            title: "Song".into(),
            album: "Album".into(),
            duration_ms: 120_000,
        }
    }

    #[tokio::test]
    async fn search_recovers_when_the_exact_lookup_stays_unavailable() {
        let found = answer(
            r#"[{"trackName":"Song","artistName":"Artist","duration":120,"syncedLyrics":"[00:01.00] A test line"}]"#,
        );
        let (api, server) =
            lrclib(vec![UNAVAILABLE.to_owned(), UNAVAILABLE.to_owned(), found]).await;
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        let lyrics = lookup(&http, &api, &outage_query()).await.unwrap().unwrap();
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines[0].text, "A test line");
        assert_eq!(server.await.unwrap(), ["/get", "/get", "/search"]);
    }

    #[tokio::test]
    async fn a_short_503_is_retried_before_search() {
        let found = answer(r#"{"plainLyrics":"A test line"}"#);
        let (api, server) = lrclib(vec![UNAVAILABLE.to_owned(), found]).await;
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        assert!(
            lookup(&http, &api, &outage_query())
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(server.await.unwrap(), ["/get", "/get"]);
    }

    #[tokio::test]
    async fn an_empty_search_after_a_failed_exact_lookup_is_not_a_cached_miss() {
        let (api, server) = lrclib(vec![
            UNAVAILABLE.to_owned(),
            UNAVAILABLE.to_owned(),
            answer("[]"),
        ])
        .await;
        let root =
            std::env::temp_dir().join(format!("spotifast-lyrics-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        assert!(
            fetch_from(&http, &api, &root, &outage_query())
                .await
                .is_err()
        );
        assert!(
            !root
                .join(format!("{}.json", cache_key(&outage_query())))
                .exists()
        );
        assert_eq!(server.await.unwrap(), ["/get", "/get", "/search"]);
    }

    #[tokio::test]
    async fn outages_keep_old_lyrics_without_renewing_their_cache_or_reusing_old_misses() {
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        let root =
            std::env::temp_dir().join(format!("spotifast-lyrics-stale-{}", std::process::id()));
        let path = root.join(format!("{}.json", cache_key(&outage_query())));
        for found in [from_text("[00:01.00] A test line"), None] {
            write_cache(&path, &found);
            let stale = std::time::SystemTime::now() - CACHE_LIFETIME - Duration::from_secs(60);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(stale))
                .unwrap();
            assert!(read_cache(&path).is_none());
            let (api, server) = lrclib(vec![UNAVAILABLE; 4]).await;
            let result = fetch_from(&http, &api, &root, &outage_query()).await;
            if found.is_some() {
                assert_eq!(result.unwrap().unwrap().lines[0].text, "A test line");
            } else {
                assert!(result.is_err());
            }
            assert!(
                std::fs::metadata(&path)
                    .unwrap()
                    .modified()
                    .unwrap()
                    .elapsed()
                    .unwrap()
                    > CACHE_LIFETIME
            );
            assert_eq!(
                server.await.unwrap(),
                ["/get", "/get", "/search", "/search"]
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn a_long_retry_after_is_not_shortened_or_bypassed_by_search() {
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        for wait in ["60", "Thu, 29 Oct 2099 12:00:00 GMT"] {
            let response = format!(
                "HTTP/1.1 503 Service Unavailable\r\nRetry-After: {wait}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let (api, server) = lrclib(vec![response]).await;
            let result =
                tokio::time::timeout(Duration::from_secs(1), lookup(&http, &api, &outage_query()))
                    .await
                    .unwrap();
            assert!(result.unwrap_err().to_string().contains("503"));
            assert_eq!(server.await.unwrap(), ["/get"]);
        }
    }

    #[tokio::test]
    async fn a_busy_lrclib_is_asked_again_when_it_says() {
        let found = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]";
        let (api, server) = lrclib(vec![LIMITED, LIMITED, found]).await;
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        let answer = get_from::<Vec<Record>>(&http, &api, "/search", &[]).await;
        assert!(matches!(answer, Ok(Some(records)) if records.is_empty()));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_lrclib_that_stays_busy_is_an_error() {
        let answers = vec![LIMITED; RATE_LIMIT_RETRIES as usize + 1];
        let (api, server) = lrclib(answers).await;
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        let answer = get_from::<Vec<Record>>(&http, &api, "/search", &[]).await;
        let error = answer.expect_err("still limited");
        assert!(error.to_string().contains("429"), "{error}");
        server.await.unwrap();
    }

    #[test]
    fn a_featuring_is_cut_where_it_starts_whatever_the_case_costs() {
        // The cut is found in a lower-cased copy and applied to the original,
        // and lower casing is not always the same number of bytes. Turkish
        // 'İ' grows by one byte, so every offset past it points one byte too
        // far into the title, and the letters between are kept.
        assert_eq!(
            clean_title("\u{130}\u{130} feat. Someone"),
            "\u{130}\u{130}"
        );
        assert_eq!(clean_artist("\u{130}zel feat. Someone"), "\u{130}zel");

        // Capital sharp s shrinks by one, so the offset points one byte SHORT
        // -- and one byte short of the end of a character is a panic.
        assert_eq!(
            clean_title("\u{1e9e} caf\u{e9} feat. Someone"),
            "\u{1e9e} caf\u{e9}"
        );

        // The ASCII case, which already worked, still does.
        assert_eq!(clean_title("Song feat. Someone"), "Song");
        assert_eq!(clean_title("Song ft. Someone"), "Song");
        assert_eq!(clean_artist("Artist featuring Other"), "Artist");
    }

    #[test]
    fn titles_lose_what_a_database_leaves_out() {
        assert_eq!(clean_title("Song (Remastered 2011)"), "Song");
        assert_eq!(clean_title("Song - Live at Wembley"), "Song");
        assert_eq!(clean_title("Song - 2009 Remaster"), "Song");
        assert_eq!(clean_title("Song (feat. Someone)"), "Song");
        assert_eq!(clean_title("Song feat. Someone"), "Song");
        assert_eq!(clean_title("Song ft. Someone"), "Song");
        assert_eq!(clean_title("Song (Part One)"), "Song (Part One)");
        assert_eq!(clean_title("Hyphen - Ated"), "Hyphen - Ated");
        assert_eq!(clean_title("(Remastered)"), "(Remastered)", "never empty");
        assert_eq!(clean_title("Feat\u{200b}ure"), "Feature");
    }

    #[test]
    fn artists_keep_their_first_name() {
        assert_eq!(clean_artist("TOOL;Tool"), "TOOL");
        assert_eq!(clean_artist("Artist feat. Guest"), "Artist");
        assert_eq!(clean_artist("Artist (feat. Guest)"), "Artist");
        assert_eq!(clean_artist("Beyoncé"), "Beyoncé");
    }

    #[test]
    fn matching_is_loose_about_case_accents_and_punctuation() {
        assert!(loose_match("Beyoncé", "beyonce"));
        assert!(loose_match("Rock & Roll", "rock and roll"));
        assert!(loose_match("Don't Stop", "dont stop"));
        assert!(loose_match("Song (Live)", "Song"));
        assert!(!loose_match("Something", "Else"));
        assert!(!loose_match("", "Else"));
    }

    fn record(track: &str, artist: &str, duration: f64, synced: bool) -> Record {
        Record {
            track_name: track.into(),
            artist_name: artist.into(),
            duration: Some(duration),
            instrumental: false,
            synced_lyrics: synced.then(|| "[00:01.00] a".to_string()),
            plain_lyrics: Some("a".to_string()),
            ..Record::default()
        }
    }

    #[test]
    fn the_closest_length_wins_and_synced_breaks_ties() {
        let query = Query {
            artist: "Artist".into(),
            title: "Song".into(),
            album: String::new(),
            duration_ms: 200_000,
        };
        let picked = pick(
            vec![
                record("Song", "Artist", 260.0, true),
                record("Song", "Artist", 201.0, false),
                record("Song", "Artist", 202.0, true),
                record("Other", "Artist", 200.0, true),
            ],
            &query,
        )
        .unwrap();
        assert_eq!(picked.duration, Some(202.0));
        assert!(pick(vec![record("Song", "Artist", 400.0, true)], &query).is_none());
    }

    #[test]
    fn lrc_lines_parse_and_sort() {
        let lines = parse_lrc(
            "[ar:Someone]\n[00:12.50]First\n[00:05]Early\n[01:00.1][02:00.123]Twice\n\nNo stamp\n",
        );
        let times: Vec<u32> = lines.iter().filter_map(|line| line.at_ms).collect();
        assert_eq!(times, vec![5_000, 12_500, 60_100, 120_123]);
        assert_eq!(lines[0].text, "Early");
        assert_eq!(lines[2].text, "Twice");
        assert_eq!(lines[3].text, "Twice");
    }

    #[test]
    fn the_active_line_is_the_last_one_started() {
        let lyrics = Lyrics {
            lines: parse_lrc("[00:05]a\n[00:10]b\n[00:15]c"),
            synced: true,
            instrumental: false,
        };
        assert_eq!(lyrics.active_line(0), None);
        assert_eq!(lyrics.active_line(5_000), Some(0));
        assert_eq!(lyrics.active_line(12_000), Some(1));
        assert_eq!(lyrics.active_line(99_000), Some(2));
        let plain = Lyrics {
            lines: vec![Line::default()],
            synced: false,
            instrumental: false,
        };
        assert_eq!(plain.active_line(5_000), None);
    }

    #[test]
    fn records_turn_into_lyrics() {
        let mut instrumental = record("Song", "Artist", 100.0, false);
        instrumental.instrumental = true;
        assert!(instrumental.lyrics().unwrap().instrumental);
        let synced = record("Song", "Artist", 100.0, true).lyrics().unwrap();
        assert!(synced.synced);
        let plain = record("Song", "Artist", 100.0, false).lyrics().unwrap();
        assert!(!plain.synced);
        assert_eq!(plain.lines.len(), 1);
        let nothing = Record::default();
        assert!(nothing.lyrics().is_none());
    }

    #[test]
    fn enhanced_lrc_times_each_word_and_keeps_other_text() {
        let lines = parse_lrc(
            "[00:01.00]<00:01.00>Hel<00:01.50>lo <00:02.00>wörld<00:03.00>\n\
             [00:04.00]żółw <3\n\
             [99999999:00.00]Never\n",
        );
        assert_eq!(lines.len(), 2, "a stamp past any song is no line");
        assert_eq!(lines[0].text, "Hello wörld");
        let words: Vec<_> = lines[0]
            .words
            .iter()
            .map(|word| (word.start_ms, word.end_ms, word.text.as_str()))
            .collect();
        assert_eq!(
            words,
            [
                (1_000, 1_500, "Hel"),
                (1_500, 2_000, "lo "),
                (2_000, 3_000, "wörld")
            ]
        );
        assert_eq!(lines[1].text, "żółw <3", "a `<` that opens no stamp stays");
        assert!(lines[1].words.is_empty());
    }

    #[test]
    fn the_view_wakes_for_the_next_word_or_line() {
        let lyrics = Lyrics {
            lines: parse_lrc("[00:01.00]<00:01.00>One <00:01.40>two\n[00:05.00]Next\n"),
            synced: true,
            instrumental: false,
        };
        assert!(lyrics.has_words());
        assert_eq!(lyrics.next_change(0), Some(1_000));
        assert_eq!(lyrics.next_change(1_100), Some(1_400), "the next word");
        assert!(lyrics.singing(1_100));
        assert!(!lyrics.singing(4_000), "between lines nothing moves");
        assert_eq!(lyrics.next_change(2_000), Some(5_000), "then the next line");
        assert_eq!(lyrics.next_change(6_000), None);
    }

    #[test]
    fn a_word_fills_over_the_time_it_is_sung() {
        let word = Word {
            start_ms: 1_000,
            end_ms: 1_800,
            text: "love ".into(),
        };
        assert_eq!(word.progress(999), 0.0);
        assert_eq!(word.progress(1_200), 0.25);
        assert_eq!(word.progress(1_800), 1.0);
        assert!(word.fills_by_letter());
        let joined = Word {
            text: "\u{928}\u{92e}\u{938}\u{94d}\u{924}\u{947}".into(),
            ..word.clone()
        };
        assert!(!joined.fills_by_letter(), "Devanagari fills whole");
        let instant = Word {
            end_ms: 1_000,
            ..word
        };
        assert_eq!(instant.progress(1_000), 1.0);
    }

    #[test]
    fn only_a_real_track_id_is_taken_from_a_uri() {
        assert_eq!(
            spotify_track_id("spotify:track:4uLU6hMCjMI75M1A2tKUQC"),
            Some("4uLU6hMCjMI75M1A2tKUQC")
        );
        for uri in [
            "spotify:track:/../../x",
            "spotify:track:4uLU6hMCjMI75M1A2tKU..",
            "spotify:track:4uLU6hMCjMI75M1A2tKUQCX",
            "spotify:episode:4uLU6hMCjMI75M1A2tKUQC",
            "spotify:local:a:b:c:1",
        ] {
            assert_eq!(spotify_track_id(uri), None, "{uri}");
        }
    }

    fn temp_cache(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spotifast-lyrics-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    const TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="1s" end="2s"><span begin="1s" end="1.5s">Word</span> <span begin="1.5s" end="2s">timed</span></p></div></body></tt>"#;

    #[tokio::test]
    async fn the_ttml_database_is_asked_by_track_id_and_remembered() {
        let id = "4uLU6hMCjMI75M1A2tKUQC";
        let cache = temp_cache("ttml-db");
        let http = reqwest::Client::new();
        let (api, server) = lrclib(vec![format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{TTML}",
            TTML.len()
        )])
        .await;
        let found = fetch_ttml_db_from(&http, &api, &cache, id)
            .await
            .unwrap()
            .unwrap();
        assert!(found.has_words());
        assert_eq!(found.lines[0].text, "Word timed");
        assert_eq!(server.await.unwrap(), [format!("/{id}.ttml")]);
        // The server is gone; the answer comes from the cache.
        let again = fetch_ttml_db_from(&http, &api, &cache, id).await.unwrap();
        assert_eq!(again, Some(found));
        let _ = std::fs::remove_dir_all(cache);
    }

    #[tokio::test]
    async fn a_song_missing_from_the_ttml_database_is_a_remembered_none() {
        let id = "000000000000000000none";
        let cache = temp_cache("ttml-db-none");
        let http = reqwest::Client::new();
        let (api, server) = lrclib(vec![
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ])
        .await;
        assert_eq!(
            fetch_ttml_db_from(&http, &api, &cache, id).await.unwrap(),
            None
        );
        server.await.unwrap();
        assert_eq!(
            fetch_ttml_db_from(&http, &api, &cache, id).await.unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(cache);
    }

    #[tokio::test]
    async fn a_song_filed_under_another_service_is_found_by_name() {
        let cache = temp_cache("ttml-db-name");
        let http = reqwest::Client::new();
        let index = [
            r#"{"metadata":[["musicName",["Other Song"]],["artists",["Artist"]]],"rawLyricFile":"1-1-a.ttml"}"#,
            r#"{"metadata":[["musicName",["Song"]],["artists",["Someone / Artist"]],["appleMusicId",["1"]]],"rawLyricFile":"2-2-b.ttml"}"#,
            r#"{"metadata":[["musicName",["Song"]],["artists",["Artist"]]],"rawLyricFile":"../escape.ttml"}"#,
        ]
        .join("\n");
        let file = |body: &str| {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let (api, server) = lrclib(vec![file(&index), file(TTML)]).await;
        let found = fetch_ttml_db_by_name_from(&http, &api, &cache, &outage_query())
            .await
            .unwrap()
            .unwrap();
        assert!(found.has_words());
        assert_eq!(
            server.await.unwrap(),
            ["/metadata/raw-lyrics-index.jsonl", "/raw-lyrics/2-2-b.ttml"],
            "the matching song only, and never a path that leaves the folder"
        );
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn lyrics_must_fit_inside_the_track() {
        let lyrics = Lyrics {
            lines: parse_lrc("[00:01.00]<00:01.00>One <00:100.00>two<00:110.00>\n"),
            synced: true,
            instrumental: false,
        };
        assert!(fits_length(&lyrics, 120_000));
        assert!(!fits_length(&lyrics, 100_000), "a shorter cut");
        assert!(!fits_length(&lyrics, 300_000), "an extended mix");
    }

    fn word_record(duration: f64) -> String {
        let lyricsfile = "lines:\n- text: Same old\n  start_ms: 1000\n  end_ms: 2000\n  words:\n  - text: 'Same '\n    start_ms: 1000\n  - text: old\n    start_ms: 1500\n";
        serde_json::json!({
            "trackName": "Song",
            "artistName": "Artist",
            "duration": duration,
            "syncedLyrics": "[00:01.00] Same old",
            "hasWordSync": true,
            "lyricsfile": lyricsfile,
        })
        .to_string()
    }

    #[tokio::test]
    async fn word_timings_come_from_lrclib_for_the_same_recording_only() {
        let http = reqwest::Client::new();
        let query = outage_query();

        let cache = temp_cache("words-exact");
        let (api, server) = lrclib(vec![answer(&word_record(120.0))]).await;
        let found = fetch_words_from(&http, &api, &cache, &query)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.lines[0].words[1].start_ms, 1_500);
        assert_eq!(server.await.unwrap(), ["/get"]);
        let _ = std::fs::remove_dir_all(cache);

        // Ten seconds longer is another recording: its words would land
        // late, so the line timing stays.
        let cache = temp_cache("words-drift");
        let (api, server) = lrclib(vec![
            answer(&word_record(130.0)),
            answer(&format!("[{}]", word_record(130.0))),
        ])
        .await;
        assert_eq!(
            fetch_words_from(&http, &api, &cache, &query).await.unwrap(),
            None
        );
        assert_eq!(server.await.unwrap(), ["/get", "/search"]);
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn a_word_timed_record_is_read_with_its_words_and_preferred() {
        let record: Record = serde_json::from_str(&word_record(120.0)).unwrap();
        let lyrics = record.lyrics().unwrap();
        assert!(lyrics.has_words());
        let line_timed = record_with_lrc();
        assert!(score(&record, &outage_query()) > score(&line_timed, &outage_query()));
    }

    fn record_with_lrc() -> Record {
        record("Song", "Artist", 120.0, true)
    }
}

#[cfg(test)]
mod order_tests {
    use super::{Line, Lyrics};

    /// Lines listed out of order are put in the order they are sung, so the
    /// sung line only ever moves on.
    #[test]
    fn timed_lines_are_put_in_the_order_they_are_sung() {
        let line = |at: u32, text: &str| Line {
            at_ms: Some(at),
            text: text.into(),
            ..Line::default()
        };
        let lyrics = Lyrics {
            lines: vec![line(5_000, "b"), line(1_000, "a"), line(9_000, "c")],
            synced: true,
            instrumental: false,
        }
        .in_order();
        let texts: Vec<&str> = lyrics.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["a", "b", "c"]);
        assert_eq!(lyrics.active_line(6_000), Some(1));
        // Untimed words keep the order the text has.
        let text = Lyrics {
            lines: vec![line(5_000, "b"), line(1_000, "a")],
            synced: false,
            instrumental: false,
        }
        .in_order();
        assert_eq!(text.lines[0].text, "b");
    }
}
