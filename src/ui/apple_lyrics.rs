//! Lyrics drawn the way Apple Music draws them, one of the two styles the
//! listener can choose; the other is [`super::spotify_lyrics`].
//!
//! Every syllable grows, lifts and glows on springs while it is sung, and a
//! soft gradient sweeps through it with the voice. A syllable held for a
//! second or more is split into letters that rise one after another. Lines
//! away from the sung one blur with their distance, long instrumental gaps
//! show three breathing dots, and each row follows the song on a spring of
//! its own, a little after the row above it, so the lyrics flow up instead
//! of jumping.
//!
//! The layout never changes while a line is sung: growing is a transform of
//! the drawn letters, never a new size laid out, so no word rewraps and no
//! row moves under the reader. Lyrics timed by the line only light up and
//! grow a whole line at a time, with the same blur and the same flow.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::{Color32, Galley, Pos2, Rect, Sense, Vec2, pos2, vec2};

use crate::lyrics::{Lyrics, Word};
use crate::theme;

use super::spotify_lyrics::Shown;

// ---------------------------------------------------------------- springs

/// A damped spring after Fraktality's `spr`: it is solved
/// exactly for any step, so a slow frame never makes it overshoot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spring {
    pub value: f32,
    velocity: f32,
    pub goal: f32,
    /// Undamped frequency, in hertz.
    frequency: f32,
    /// 1 is critically damped; less overshoots.
    damping: f32,
}

impl Spring {
    pub(super) const fn new(value: f32, frequency: f32, damping: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            goal: value,
            frequency,
            damping,
        }
    }

    /// Moves the spring `dt` seconds on.
    pub(super) fn step(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let f = self.frequency * std::f32::consts::TAU;
        let d = self.damping;
        let goal = self.goal;
        let offset = self.value - goal;
        let v = self.velocity;
        if d < 1.0 {
            let q = (-d * f * dt).exp();
            let c = (1.0 - d * d).sqrt();
            let (j, i) = (dt * f * c).sin_cos();
            let z = j / c;
            let y = j / (f * c);
            self.value = (offset * (i + z * d) + v * y) * q + goal;
            self.velocity = (v * (i - z * d) - offset * z * f) * q;
        } else {
            let q = (-f * dt).exp();
            let w = dt * q;
            self.value = offset * (q + w * f) + v * w + goal;
            self.velocity = v * (q - w * f) - offset * w * f * f;
        }
        if !self.value.is_finite() || !self.velocity.is_finite() {
            self.snap();
        }
    }

    /// Whether it still moves by more than `tolerance`. One that does not
    /// is put to rest on its goal, so it stops asking for frames.
    pub(super) fn moving(&mut self, tolerance: f32) -> bool {
        if (self.value - self.goal).abs() <= tolerance && self.velocity.abs() <= tolerance * 20.0 {
            self.snap();
            false
        } else {
            true
        }
    }

    pub(super) fn snap(&mut self) {
        self.value = self.goal;
        self.velocity = 0.0;
    }
}

// ---------------------------------------------------------------- splines

/// The value of a smooth curve through `points` at `t`: a cubic Hermite
/// spline with Catmull-Rom tangents, flat past either end.
pub(super) fn spline(points: &[(f32, f32)], t: f32) -> f32 {
    let last = points.len() - 1;
    if t <= points[0].0 {
        return points[0].1;
    }
    if t >= points[last].0 {
        return points[last].1;
    }
    let k = points
        .windows(2)
        .position(|pair| t <= pair[1].0)
        .unwrap_or(last - 1);
    let tangent = |i: usize| {
        let (a, b) = (i.saturating_sub(1), (i + 1).min(last));
        (points[b].1 - points[a].1) / (points[b].0 - points[a].0)
    };
    let (x0, y0) = points[k];
    let (x1, y1) = points[k + 1];
    let h = x1 - x0;
    let s = (t - x0) / h;
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0) * y0
        + (s3 - 2.0 * s2 + s) * h * tangent(k)
        + (-2.0 * s3 + 3.0 * s2) * y1
        + (s3 - s2) * h * tangent(k + 1)
}

const WORD_SCALE: [(f32, f32); 3] = [(0.0, 0.95), (0.7, 1.04), (1.0, 1.0)];
/// Lift, as a share of the font size: down a hair before, up while sung.
const WORD_LIFT: [(f32, f32); 3] = [(0.0, 0.01), (0.9, -1.0 / 60.0), (1.0, 0.0)];
const WORD_GLOW: [(f32, f32); 4] = [(0.0, 0.0), (0.15, 1.0), (0.6, 1.0), (1.0, 0.0)];
const LETTER_SCALE: [(f32, f32); 3] = [(0.0, 0.95), (0.7, 1.175), (1.0, 1.0)];
const LETTER_LIFT: [(f32, f32); 3] = [(0.0, 0.01), (0.9, -1.0 / 56.0), (1.0, 0.0)];

const DOT_SCALE: [(f32, f32); 3] = [(0.0, 0.75), (0.7, 1.05), (1.0, 1.0)];
const DOT_LIFT: [(f32, f32); 3] = [(0.0, 0.0), (0.9, -0.12), (1.0, 0.0)];
const DOT_GLOW: [(f32, f32); 3] = [(0.0, 0.0), (0.6, 1.0), (1.0, 1.0)];
const DOT_OPACITY: [(f32, f32); 3] = [(0.0, 0.35), (0.6, 1.0), (1.0, 1.0)];

/// A syllable held this long is split into letters that rise in turn.
const LETTERS_FROM_MS: u32 = 1_000;
/// A gap between lines this long shows the dots.
const DOTS_FROM_MS: u32 = 3_000;
/// How long the dots take to pop away at the end of their gap.
const DOTS_POP_MS: u32 = 450;

/// How lit a sung letter is, and one still to come.
const LIT: f32 = 0.92;
const DIM: f32 = 0.55;
/// How strong a line other than the sung one is: quiet, yet readable over
/// a bright cover.
const QUIET_LINE: f32 = 0.65;
/// How much of a word the soft edge of the sweep spans, in percent.
const SWEEP_EDGE: f32 = 20.0;

/// How much a line blurs for each line it is away from the sung one, and
/// at most, in points at a 36-point font.
const BLUR_PER_LINE: f32 = 1.25;
const BLUR_MAX: f32 = 1.25 * 5.465;

/// The rows' spring, and how long each row below the sung one waits after
/// the row above it before it follows, shrinking by `CASCADE_DECAY` a row.
const SCROLL_HZ: f32 = 2.1;
/// The least room above the sung line.
const TOP_ROOM: f32 = 12.0;
/// How large a whole line is drawn while it is not the sung one.
const WHOLE_REST: f32 = 0.96;
const CASCADE_MS: f64 = 42.0;
const CASCADE_DECAY: f64 = 0.9;

fn ease_sin_out(t: f32) -> f32 {
    (t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin()
}

// ---------------------------------------------------------------- what is shown

/// What one entry in the view is, with when it starts and ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    /// A line of the lyrics, by its index.
    Line(usize),
    /// The breathing dots over an instrumental gap.
    Dots,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Timed {
    pub entry: Entry,
    pub start_ms: u32,
    pub end_ms: u32,
}

/// When line `index` ends: as the source says, or when its last word does,
/// or when the next line starts.
fn line_end(lyrics: &Lyrics, index: usize, start: u32) -> u32 {
    let line = &lyrics.lines[index];
    let words = line
        .words
        .iter()
        .chain(&line.background)
        .map(|word| word.end_ms)
        .max();
    let next = lyrics.lines[index + 1..]
        .iter()
        .filter_map(|line| line.at_ms)
        .find(|&at| at > start);
    line.end_ms
        .or(words)
        .or(next)
        .unwrap_or(start + 4_000)
        .max(start)
}

/// The entries the view shows, in order: every line with words, and the
/// dots wherever the song goes on without any for `DOTS_FROM_MS` or more,
/// before the first line included. Lyrics without timing show every line,
/// blank ones too, as the text has them.
pub(super) fn entries(lyrics: &Lyrics) -> Vec<Timed> {
    if !lyrics.synced {
        return (0..lyrics.lines.len())
            .map(|index| Timed {
                entry: Entry::Line(index),
                start_ms: 0,
                end_ms: 0,
            })
            .collect();
    }
    let mut out = Vec::new();
    let mut last_end: Option<u32> = None;
    for (index, line) in lyrics.lines.iter().enumerate() {
        let Some(start) = line.at_ms else { continue };
        if line.text.trim().is_empty() {
            continue;
        }
        let gap_from = last_end.unwrap_or(0);
        if start >= gap_from.saturating_add(DOTS_FROM_MS) {
            out.push(Timed {
                entry: Entry::Dots,
                start_ms: gap_from,
                end_ms: start,
            });
        }
        let end = line_end(lyrics, index, start);
        out.push(Timed {
            entry: Entry::Line(index),
            start_ms: start,
            end_ms: end,
        });
        last_end = Some(last_end.map_or(end, |last| last.max(end)));
    }
    out
}

/// The entry being sung at `position_ms`: the last one started, or `None`
/// before the first.
pub(super) fn active_entry(entries: &[Timed], position_ms: u32, synced: bool) -> Option<usize> {
    if !synced {
        return None;
    }
    entries
        .partition_point(|timed| timed.start_ms <= position_ms)
        .checked_sub(1)
}

/// How long row `below` rows under the sung one waits before it follows.
pub(super) fn cascade_delay(below: usize) -> f64 {
    // 42 ms for the first row, each next one a tenth less: a geometric sum.
    CASCADE_MS * (1.0 - CASCADE_DECAY.powi(below as i32)) / (1.0 - CASCADE_DECAY)
}

/// Where a word's gradient edge is, in percent of its width: -20 before
/// it is sung, sweeping to 100 as it is.
fn sweep(progress: f32) -> f32 {
    -SWEEP_EDGE + (100.0 + SWEEP_EDGE) * progress
}

/// How lit a point `percent` across a word is with the edge at `edge`.
fn lit_at(percent: f32, edge: f32) -> f32 {
    1.0 - ((percent - edge) / SWEEP_EDGE).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------- layout

/// One drawn piece of a line: a syllable, or one letter of a held one.
#[derive(Clone, Debug)]
struct Piece {
    text: String,
    /// Top left within the entry, as laid out.
    at: Vec2,
    size: Vec2,
    small: bool,
    start_ms: u32,
    end_ms: u32,
    /// Which letter of its syllable it is, and of how many, when split.
    letter: Option<(u32, u32)>,
}

#[derive(Clone, Debug)]
enum Body {
    Pieces(Vec<Piece>),
    /// A line drawn whole: right-to-left text, or a line whose words have
    /// no timing.
    Whole {
        text: String,
        /// The vocals behind it, set small under it, and how far down.
        backing: Option<(String, f32)>,
        right: bool,
    },
    Dots {
        right: bool,
    },
}

#[derive(Clone, Debug)]
struct Laid {
    timed: Timed,
    body: Body,
    height: f32,
}

/// Measures text in a font.
struct Measure<'a> {
    painter: &'a egui::Painter,
}

impl Measure<'_> {
    fn galley(&self, text: &str, font: &egui::FontId) -> Arc<Galley> {
        self.painter
            .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
    }
    fn width(&self, text: &str, font: &egui::FontId) -> f32 {
        self.galley(text, font).size().x
    }
    fn space(&self, font: &egui::FontId) -> f32 {
        (self.width("a a", font) - self.width("aa", font)).max(font.size * 0.2)
    }
}

/// Whether a line may break before or after `c` without a space: the
/// scripts written without any.
fn stands_alone(c: char) -> bool {
    matches!(u32::from(c),
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

/// `word` cut into `parts`, each with a share of its time by its length.
fn share_out<'a>(word: &Word, parts: impl Iterator<Item = &'a str>) -> Vec<Word> {
    let letters = word.text.chars().count().max(1) as u64;
    let span = u64::from(word.end_ms.saturating_sub(word.start_ms));
    let at = |done: u64| word.start_ms + (span * done / letters) as u32;
    let mut done = 0;
    parts
        .map(|part| {
            let start_ms = at(done);
            done += part.chars().count() as u64;
            Word {
                start_ms,
                end_ms: at(done),
                text: part.to_owned(),
            }
        })
        .collect()
}

/// `words` with those that hold several words, or that are wider than
/// `width` on their own, cut into pieces a row can break between. A source
/// may time a whole phrase as one, and some scripts write no spaces.
fn breakable(words: &[Word], width: f32, measure: impl Fn(&str) -> f32) -> Vec<Word> {
    let mut out = Vec::with_capacity(words.len());
    for word in words {
        let phrase = word.text.trim().contains(char::is_whitespace);
        let parts = if phrase {
            share_out(word, word.text.split_inclusive(char::is_whitespace))
        } else {
            vec![word.clone()]
        };
        for part in parts {
            let text = part.text.trim();
            let cuts = part.fills_by_letter() || text.chars().all(stands_alone);
            if cuts && text.chars().nth(1).is_some() && measure(text) > width {
                let letters = part
                    .text
                    .char_indices()
                    .map(|(at, c)| &part.text[at..at + c.len_utf8()]);
                out.extend(share_out(&part, letters));
            } else {
                out.push(part);
            }
        }
    }
    out
}

/// `words` as pieces wrapped within `width`, starting at `top`, breaking
/// between words, or within one only when it is wider than a row. Returns
/// the pieces and the height they take.
fn lay_words(
    measure: &Measure,
    words: &[Word],
    font: &egui::FontId,
    small: bool,
    width: f32,
    top: f32,
    right: bool,
) -> (Vec<Piece>, f32) {
    let row_height = measure.galley("Ag", font).size().y;
    let space = measure.space(font);
    let words = breakable(words, width, |text| measure.width(text, font));
    // Each word: its syllables' pieces with x from the word's start, its
    // width, and whether a space follows it.
    let mut groups: Vec<(Vec<Piece>, f32, bool)> = Vec::new();
    let mut current: Vec<Piece> = Vec::new();
    let mut x = 0.0;
    for (index, word) in words.iter().enumerate() {
        let text = word.text.trim();
        let spaced = word.text.ends_with(char::is_whitespace);
        if !text.is_empty() {
            let held = word.end_ms.saturating_sub(word.start_ms) >= LETTERS_FROM_MS;
            let split = !small && held && word.fills_by_letter();
            if split {
                let count = text.chars().count() as u32;
                for (n, letter) in text.chars().enumerate() {
                    let letter = letter.to_string();
                    let size = measure.galley(&letter, font).size();
                    current.push(Piece {
                        text: letter,
                        at: vec2(x, 0.0),
                        size,
                        small,
                        start_ms: word.start_ms,
                        end_ms: word.end_ms,
                        letter: Some((n as u32, count)),
                    });
                    x += size.x;
                }
            } else {
                let size = measure.galley(text, font).size();
                current.push(Piece {
                    text: text.to_owned(),
                    at: vec2(x, 0.0),
                    size,
                    small,
                    start_ms: word.start_ms,
                    end_ms: word.end_ms,
                    letter: None,
                });
                x += size.x;
            }
        }
        if spaced || index + 1 == words.len() {
            if !current.is_empty() {
                groups.push((std::mem::take(&mut current), x, spaced));
            }
            x = 0.0;
        }
    }
    // A word wider than a row breaks between its syllables.
    let groups = groups
        .into_iter()
        .flat_map(|(pieces, group_width, spaced)| {
            if group_width <= width {
                return vec![(pieces, group_width, spaced)];
            }
            let last = pieces.len().saturating_sub(1);
            pieces
                .into_iter()
                .enumerate()
                .map(|(n, mut piece)| {
                    piece.at.x = 0.0;
                    let own = piece.size.x;
                    (vec![piece], own, spaced && n == last)
                })
                .collect()
        });
    // Rows of words.
    let mut rows: Vec<(Vec<Piece>, f32)> = Vec::new();
    let mut row: Vec<Piece> = Vec::new();
    let mut row_width = 0.0f32;
    let mut cursor = 0.0f32;
    for (pieces, group_width, spaced) in groups {
        if !row.is_empty() && cursor + group_width > width {
            rows.push((std::mem::take(&mut row), row_width));
            cursor = 0.0;
        }
        for mut piece in pieces {
            piece.at.x += cursor;
            row.push(piece);
        }
        row_width = cursor + group_width;
        cursor += group_width + if spaced { space } else { 0.0 };
    }
    if !row.is_empty() {
        rows.push((row, row_width));
    }
    let mut out = Vec::new();
    let mut y = top;
    for (pieces, row_width) in rows {
        let shift = if right {
            (width - row_width).max(0.0)
        } else {
            0.0
        };
        for mut piece in pieces {
            piece.at += vec2(shift, y);
            out.push(piece);
        }
        y += row_height;
    }
    (out, y - top)
}

#[derive(Clone, Copy)]
struct Fonts {
    lead: f32,
}

impl Fonts {
    fn lead(self) -> egui::FontId {
        theme::bold(self.lead)
    }
    fn small(self) -> egui::FontId {
        theme::bold((self.lead * 0.72).round())
    }
}

fn lay_out(painter: &egui::Painter, lyrics: &Lyrics, width: f32, fonts: Fonts) -> Vec<Laid> {
    let measure = Measure { painter };
    let wrap = width * 0.96;
    let lead = fonts.lead();
    let small = fonts.small();
    let row = measure.galley("Ag", &lead).size().y;
    entries(lyrics)
        .into_iter()
        .map(|timed| {
            let Entry::Line(index) = timed.entry else {
                // The dots sit on the side of the line that follows them.
                let right = lyrics
                    .lines
                    .iter()
                    .find(|line| line.at_ms.is_some_and(|at| at >= timed.end_ms))
                    .is_some_and(|line| line.opposite);
                return Laid {
                    timed,
                    body: Body::Dots { right },
                    height: row,
                };
            };
            let line = &lyrics.lines[index];
            let rtl = fastframe_ui::bidi::has_rtl(&line.text)
                || line
                    .background
                    .iter()
                    .any(|word| fastframe_ui::bidi::has_rtl(&word.text));
            if !lyrics.synced || line.words.is_empty() || rtl {
                let text = line.text.clone();
                let tall = |text: &str, font: &egui::FontId| {
                    crate::bidi::layout(
                        painter,
                        text,
                        font.clone(),
                        Color32::WHITE,
                        wrap,
                        usize::MAX,
                        None,
                    )
                    .size()
                    .y
                };
                let mut height = if text.trim().is_empty() {
                    row * 0.5
                } else {
                    tall(&text, &lead)
                };
                let behind: String = line
                    .background
                    .iter()
                    .map(|word| word.text.as_str())
                    .collect();
                let behind = behind.trim();
                let mut backing = None;
                if !behind.is_empty() {
                    let down = height + row * 0.08;
                    height = down + tall(behind, &small);
                    backing = Some((behind.to_owned(), down));
                }
                return Laid {
                    timed,
                    body: Body::Whole {
                        text,
                        backing,
                        right: line.opposite,
                    },
                    height,
                };
            }
            let (mut pieces, mut height) = lay_words(
                &measure,
                &line.words,
                &lead,
                false,
                wrap,
                0.0,
                line.opposite,
            );
            if !line.background.is_empty() {
                let gap = row * 0.08;
                let (more, more_height) = lay_words(
                    &measure,
                    &line.background,
                    &small,
                    true,
                    wrap,
                    height + gap,
                    line.opposite,
                );
                pieces.extend(more);
                height += gap + more_height;
            }
            if line.opposite {
                // Rows were set against the wrap width; set them against
                // the view's edge instead.
                for piece in &mut pieces {
                    piece.at.x += width - wrap;
                }
            }
            Laid {
                timed,
                body: Body::Pieces(pieces),
                height: height.max(row * 0.5),
            }
        })
        .collect()
}

// ---------------------------------------------------------------- state

#[derive(Clone, Copy, Debug)]
struct PieceMotion {
    scale: Spring,
    lift: Spring,
    glow: Spring,
}

impl PieceMotion {
    fn new(letter: bool) -> Self {
        let (scale, lift) = if letter {
            (
                Spring::new(spline(&LETTER_SCALE, 0.0), 0.88, 0.8),
                Spring::new(spline(&LETTER_LIFT, 0.0), 1.45, 0.75),
            )
        } else {
            (
                Spring::new(spline(&WORD_SCALE, 0.0), 0.88, 0.64),
                Spring::new(spline(&WORD_LIFT, 0.0), 1.45, 0.52),
            )
        };
        Self {
            scale,
            lift,
            glow: Spring::new(0.0, 1.18, 0.56),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct DotMotion {
    scale: Spring,
    lift: Spring,
    glow: Spring,
    opacity: Spring,
}

impl Default for DotMotion {
    fn default() -> Self {
        Self {
            scale: Spring::new(spline(&DOT_SCALE, 0.0), 0.7, 0.6),
            lift: Spring::new(0.0, 1.25, 0.4),
            glow: Spring::new(0.0, 1.0, 0.5),
            opacity: Spring::new(spline(&DOT_OPACITY, 0.0), 1.0, 0.5),
        }
    }
}

/// Where a row is scrolled to, on its own spring, and the goal it keeps
/// until its turn in the cascade comes.
#[derive(Clone, Copy, Debug)]
struct RowMotion {
    offset: Spring,
    held: f32,
    from: f64,
}

#[derive(Clone, Default)]
struct State {
    lyrics_key: u64,
    layout_key: u64,
    laid: Arc<Vec<Laid>>,
    pieces: Vec<Vec<PieceMotion>>,
    dots: Vec<[DotMotion; 3]>,
    rows: Vec<RowMotion>,
    active: Option<usize>,
    following: bool,
    manual: f32,
    target: f32,
}

fn lyrics_key(uri: &str, lyrics: &Lyrics) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    uri.hash(&mut hasher);
    lyrics.synced.hash(&mut hasher);
    lyrics.lines.len().hash(&mut hasher);
    for line in &lyrics.lines {
        line.at_ms.hash(&mut hasher);
        line.end_ms.hash(&mut hasher);
        line.opposite.hash(&mut hasher);
        line.text.hash(&mut hasher);
        for word in line.words.iter().chain(&line.background) {
            word.start_ms.hash(&mut hasher);
            word.end_ms.hash(&mut hasher);
            word.text.hash(&mut hasher);
        }
    }
    hasher.finish()
}

// ---------------------------------------------------------------- drawing

/// How the view looks.
pub(super) struct Style {
    /// The lead font size.
    pub size: f32,
    /// The room between lines.
    pub gap: f32,
    /// Where the sung line sits, as a share of the view from the top.
    pub anchor: f32,
    /// The room left and right of the lines.
    pub margin: f32,
    /// Lines fade out near the view's top and bottom.
    pub edge_fade: bool,
    /// Whether the reader can scroll the lines and click one to play from
    /// it. A preview only follows the song and leaves clicks and the wheel
    /// to what it sits in.
    pub interactive: bool,
}

/// `galley` drawn `scale` times as large, from the letters it already has
/// in the font atlas.
fn scaled(galley: Arc<Galley>, scale: f32) -> Arc<Galley> {
    let mut shape = egui::epaint::TextShape::new(Pos2::ZERO, galley, Color32::TRANSPARENT);
    shape.transform(egui::emath::TSTransform::from_scaling(scale));
    // That scales the rows and their letters, and leaves each glyph where
    // and as large as it was laid out. The emoji plugin paints its pictures
    // from the glyphs, so they go along.
    for placed in &mut Arc::make_mut(&mut shape.galley).rows {
        for glyph in &mut Arc::make_mut(&mut placed.row).glyphs {
            glyph.pos *= scale;
            glyph.advance_width *= scale;
            glyph.line_height *= scale;
            glyph.font_ascent *= scale;
            glyph.font_height *= scale;
            glyph.font_face_ascent *= scale;
            glyph.font_face_height *= scale;
            glyph.uv_rect.offset *= scale;
            glyph.uv_rect.size *= scale;
        }
    }
    shape.galley
}

/// `galley` scaled by `scale`, its glyphs coloured by `color` of the share
/// of its width they are at, when given.
fn shaped(galley: &Arc<Galley>, scale: f32, color: Option<&dyn Fn(f32) -> Color32>) -> Arc<Galley> {
    let mut galley = if (scale - 1.0).abs() > 1e-4 {
        scaled(galley.clone(), scale)
    } else {
        galley.clone()
    };
    if let Some(color) = color {
        let width = galley.size().x.max(1.0);
        for placed in &mut Arc::make_mut(&mut galley).rows {
            let x0 = placed.pos.x;
            let row = Arc::make_mut(&mut placed.row);
            let range = row.visuals.glyph_vertex_range.clone();
            for vertex in &mut row.visuals.mesh.vertices[range] {
                vertex.color = color((x0 + vertex.pos.x) / width);
            }
        }
    }
    galley
}

/// Offsets and the share of the colour each copy takes, to draw text
/// softened by `blur` points: a sharp copy alone when there is none, two
/// rings of copies around it otherwise.
fn blur_copies(blur: f32) -> Vec<(Vec2, f32)> {
    if blur < 0.35 {
        return vec![(Vec2::ZERO, 1.0)];
    }
    let mut out = vec![(Vec2::ZERO, 0.3)];
    for n in 0..4 {
        let angle = std::f32::consts::FRAC_PI_4 + n as f32 * std::f32::consts::FRAC_PI_2;
        out.push((Vec2::angled(angle) * blur * 0.3, 0.22));
    }
    for n in 0..8 {
        let angle = n as f32 * std::f32::consts::FRAC_PI_4;
        out.push((Vec2::angled(angle) * blur * 0.6, 0.13));
    }
    out
}

/// Text-shaped light around a word: copies spread `radius` points, all
/// together `strength` of the colour.
fn glow_copies(radius: f32, strength: f32) -> impl Iterator<Item = (Vec2, f32)> {
    (0..8).map(move |n| {
        let angle = n as f32 * std::f32::consts::FRAC_PI_4;
        (Vec2::angled(angle) * radius, strength / 3.0)
    })
}

fn add_text(
    shapes: &mut Vec<egui::Shape>,
    galley: &Arc<Galley>,
    pos: Pos2,
    color: Option<Color32>,
    opacity: f32,
) {
    if opacity <= 0.002 {
        return;
    }
    let shape = egui::epaint::TextShape::new(pos, galley.clone(), Color32::WHITE);
    let shape = match color {
        Some(color) => shape.with_override_text_color(color),
        None => shape,
    };
    shapes.push(shape.with_opacity_factor(opacity.min(1.0)).into());
}

/// Shows `lyrics` at `position_ms` in the rest of `ui`, following the
/// song while `following`.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    id: egui::Id,
    uri: &str,
    lyrics: &Lyrics,
    position_ms: u32,
    playing: bool,
    following: bool,
    style: &Style,
) -> Shown {
    let ctx = ui.ctx().clone();
    let view = ui.available_rect_before_wrap();
    ui.allocate_rect(view, Sense::hover());
    // Where the lines go; words glow and grow a little past it.
    let column = view.shrink2(vec2(style.margin, 0.0));
    // Autoscroll lets a view's own drag area take a middle press when its id
    // is the scroll id's "area".
    let scroll_id = id.with("autoscroll");
    let area = style
        .interactive
        .then(|| ui.interact(view, scroll_id.with("area"), Sense::drag()));
    let now = ctx.input(|input| input.time);
    let dt = ctx.input(|input| input.stable_dt).clamp(0.0, 0.05);
    let reduced = crate::motion::reduced(&ctx);
    let fonts = Fonts {
        lead: style.size.round(),
    };
    let mut state = ctx
        .data_mut(|data| data.remove_temp::<State>(id))
        .unwrap_or_default();

    // What is shown, laid out again only when the words, the width or the
    // size change.
    let key = lyrics_key(uri, lyrics);
    let new_song = state.lyrics_key != key;
    let layout_key = {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        column.width().round().to_bits().hash(&mut hasher);
        fonts.lead.to_bits().hash(&mut hasher);
        ctx.pixels_per_point().to_bits().hash(&mut hasher);
        hasher.finish()
    };
    if new_song || state.layout_key != layout_key {
        let laid = lay_out(ui.painter(), lyrics, column.width(), fonts);
        let fresh = new_song || state.laid.len() != laid.len();
        if fresh {
            state.pieces = laid
                .iter()
                .map(|laid| match &laid.body {
                    Body::Pieces(pieces) => pieces
                        .iter()
                        .map(|piece| PieceMotion::new(piece.letter.is_some()))
                        .collect(),
                    _ => Vec::new(),
                })
                .collect();
            state.dots = vec![Default::default(); laid.len()];
            state.rows = Vec::new();
        } else {
            // The same lyrics laid out again: letters may have split or
            // joined, so pieces whose count changed start afresh.
            for (motions, laid) in state.pieces.iter_mut().zip(&laid) {
                if let Body::Pieces(pieces) = &laid.body
                    && pieces.len() != motions.len()
                {
                    *motions = pieces
                        .iter()
                        .map(|piece| PieceMotion::new(piece.letter.is_some()))
                        .collect();
                }
            }
        }
        state.laid = Arc::new(laid);
        state.layout_key = layout_key;
        state.lyrics_key = key;
    }
    let laid = state.laid.clone();
    let count = laid.len();
    let timed: Vec<Timed> = laid.iter().map(|laid| laid.timed).collect();
    let active = active_entry(&timed, position_ms, lyrics.synced);

    // How tall each entry is now: the dots open while their gap plays and
    // close after it.
    let heights: Vec<f32> = laid
        .iter()
        .enumerate()
        .map(|(index, laid)| match laid.body {
            Body::Dots { .. } => {
                let open = ctx.animate_bool_with_time_and_easing(
                    id.with(("dots-open", key, index)),
                    active == Some(index),
                    crate::motion::seconds(&ctx, 0.45),
                    egui::emath::easing::cubic_in_out,
                );
                laid.height * open
            }
            _ => laid.height,
        })
        .collect();
    let gaps: Vec<f32> = heights
        .iter()
        .map(|&height| style.gap * (height / style.size.max(1.0)).min(1.0))
        .collect();
    // The sung line's middle sits at the anchor, unless that would push its
    // top out of the view.
    let room_above = |height: f32| (view.height() * style.anchor - height / 2.0).max(TOP_ROOM);
    let top_room = room_above(laid.first().map_or(0.0, |laid| laid.height));
    let mut tops = Vec::with_capacity(count);
    let mut y = top_room;
    for index in 0..count {
        tops.push(y);
        y += heights[index] + gaps[index];
    }
    let total = y;

    // Where the view wants to be.
    let target = active.map_or(0.0, |index| tops[index] - room_above(heights[index]));

    let lowest = -view.height() * style.anchor;
    let highest = (total - view.height() * style.anchor).max(0.0);

    // Middle-click autoscroll moves the view as a scroll area's.
    let shown_offset = if state.following && !state.rows.is_empty() {
        state.target
    } else {
        state.manual
    };
    let autoscrolled = if style.interactive {
        crate::autoscroll::lyrics_view(ui, view, scroll_id, shown_offset - lowest, highest - lowest)
    } else {
        None
    };
    if let Some(moved) = autoscrolled {
        state.manual = moved + lowest;
    }

    // Scrolling by hand.
    let mut scrolled_by_hand = false;
    let wheel = if style.interactive && ui.rect_contains_pointer(view) {
        ctx.input(|input| input.smooth_scroll_delta.y)
    } else {
        0.0
    };
    let drag = area
        .filter(|area| area.dragged())
        .map_or(0.0, |area| area.drag_delta().y);
    if wheel != 0.0 || drag != 0.0 {
        if wheel != 0.0 {
            ctx.input_mut(|input| input.smooth_scroll_delta.y = 0.0);
        }
        if state.following || state.rows.is_empty() {
            state.manual = state.target;
        }
        state.manual -= wheel + drag;
        scrolled_by_hand = true;
    }
    let following = following && !scrolled_by_hand && autoscrolled.is_none();
    state.manual = state.manual.clamp(lowest, highest);

    // Each row follows on its own spring. When the sung line changes, or
    // the view goes back to following, the rows below the sung one each
    // wait a little longer than the one above, so the lines flow up.
    let goal = if following { target } else { state.manual };
    let restart = new_song || state.rows.len() != count;
    if restart {
        state.rows = (0..count)
            .map(|_| RowMotion {
                offset: Spring::new(goal, SCROLL_HZ, 1.0),
                held: goal,
                from: now,
            })
            .collect();
    } else if following && (state.active != active || !state.following) {
        let from = active.unwrap_or(0);
        for (index, row) in state.rows.iter_mut().enumerate() {
            row.held = row.offset.goal;
            let below = index.saturating_sub(from);
            row.from = now + cascade_delay(below) / 1_000.0;
        }
    }
    let mut moving = false;
    for (index, row) in state.rows.iter_mut().enumerate() {
        row.offset.goal = if !following || now >= row.from {
            goal
        } else {
            moving = true;
            row.held
        };
        // A row nowhere near the view, before or after, takes its place
        // at once: only what can be seen moves.
        let shown_at = |offset: f32| view.top() + tops[index] - offset;
        let seen = |offset: f32| {
            let top = shown_at(offset);
            top < view.bottom() + view.height() * 0.5
                && top + heights[index] > view.top() - view.height() * 0.5
        };
        if reduced || !(seen(row.offset.value) || seen(row.offset.goal)) {
            row.offset.snap();
        } else {
            row.offset.step(dt);
            moving |= row.offset.moving(0.1);
        }
    }
    state.active = active;
    state.following = following;
    state.target = target;

    // Draw.
    let painter = ui.painter_at(view.expand2(vec2(TOP_ROOM, 0.0)));
    let mut shown = Shown {
        active_line: active.and_then(|index| match laid[index].timed.entry {
            Entry::Line(line) => Some(line),
            Entry::Dots => None,
        }),
        seek: None,
        scrolled_by_hand,
    };
    let lead = fonts.lead();
    let small = fonts.small();
    let lit = Color32::WHITE.gamma_multiply(LIT);
    let dim = Color32::WHITE.gamma_multiply(DIM);
    let blur_scale = fonts.lead / 36.0;
    let mut shapes: Vec<egui::Shape> = Vec::new();
    for index in 0..count {
        let offset = state.rows.get(index).map_or(goal, |row| row.offset.value);
        let top = view.top() + tops[index] - offset;
        let height = heights[index];
        if top > view.bottom() || top + height < view.top() || height <= 0.5 {
            continue;
        }
        let rect = Rect::from_min_size(pos2(column.left(), top), vec2(column.width(), height));
        let entry = &laid[index];
        // A line takes clicks to play from it.
        let mut hovered = false;
        if let Entry::Line(line) = entry.timed.entry
            && lyrics.synced
            && style.interactive
        {
            let response = ui.interact(rect, id.with(("line", index)), Sense::click());
            crate::autoscroll::row(ui, &response);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, &lyrics.lines[line].text)
            });
            hovered = response.hovered();
            if response.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked()
                && let Some(at) = lyrics.lines[line].at_ms
            {
                shown.seek = Some(at);
            }
        }
        // Lines away from the sung one blur with their distance, unless
        // the reader is looking at them.
        let distance = match active {
            Some(active) => index.abs_diff(active) as f32,
            None => index as f32 + 1.0,
        };
        let wanted_blur = if lyrics.synced && following && !hovered {
            (BLUR_PER_LINE * distance).min(BLUR_MAX) * blur_scale
        } else {
            0.0
        };
        let blur = ctx.animate_value_with_time(
            id.with(("blur", key, index)),
            wanted_blur,
            crate::motion::seconds(&ctx, 0.35),
        );
        // The sung line at full strength, the others quieter; a line under
        // the pointer comes up to read.
        let emphasis = if !lyrics.synced || hovered || active == Some(index) {
            1.0
        } else {
            QUIET_LINE
        };
        let mut alpha = ctx.animate_value_with_time(
            id.with(("opacity", key, index)),
            emphasis,
            crate::motion::seconds(&ctx, 0.35),
        );
        if style.edge_fade {
            let center = rect.center().y;
            let edge = ((center - view.top()).min(view.bottom() - center) / (fonts.lead * 2.0))
                .clamp(0.0, 1.0);
            alpha *= edge * edge * (3.0 - 2.0 * edge);
        }
        if alpha <= 0.01 {
            continue;
        }
        let copies = blur_copies(blur);
        match &entry.body {
            Body::Whole {
                text,
                backing,
                right,
            } => {
                // It lights up once its time comes, and is at its full size
                // while it is the sung one.
                let animate = |part: &str, on: bool| {
                    ctx.animate_bool_with_time_and_easing(
                        id.with((part, key, index)),
                        on,
                        crate::motion::seconds(&ctx, 0.35),
                        egui::emath::easing::cubic_out,
                    )
                };
                let sung = !lyrics.synced || position_ms >= entry.timed.start_ms;
                let color = super::lyrics::blend(dim, lit, animate("whole-lit", sung));
                let large = !lyrics.synced || active == Some(index);
                let scale = WHOLE_REST + (1.0 - WHOLE_REST) * animate("whole-large", large);
                let behind = backing
                    .as_ref()
                    .map(|(text, down)| (text.as_str(), &small, *down));
                for (text, font, down) in std::iter::once((text.as_str(), &lead, 0.0)).chain(behind)
                {
                    if text.trim().is_empty() {
                        continue;
                    }
                    let galley = crate::bidi::layout(
                        ui.painter(),
                        text,
                        font.clone(),
                        Color32::WHITE,
                        column.width() * 0.96,
                        usize::MAX,
                        None,
                    );
                    let size = galley.size() * scale;
                    let sized = shaped(&galley, scale, None);
                    // Text that reads right to left hangs from its right edge.
                    let anchor = crate::bidi::galley_pos(rect, &galley);
                    let x = if *right && !crate::bidi::is_rtl(text) {
                        rect.right() - size.x
                    } else {
                        anchor.x
                    };
                    let y = rect.top() + down + (galley.size().y - size.y) / 2.0;
                    for (shift, share) in &copies {
                        add_text(
                            &mut shapes,
                            &sized,
                            pos2(x, y) + *shift,
                            Some(color),
                            share * alpha,
                        );
                    }
                }
            }
            Body::Pieces(pieces) => {
                let motions = &mut state.pieces[index];
                for (piece, motion) in pieces.iter().zip(motions.iter_mut()) {
                    let (scale, lift, glow, edge) = piece_goals(piece, position_ms);
                    motion.scale.goal = scale;
                    motion.lift.goal = lift;
                    motion.glow.goal = glow;
                    let resting = position_ms < piece.start_ms;
                    let near = rect.intersects(view.expand(fonts.lead));
                    if reduced || resting || !near {
                        // A word yet to come is pinned to rest: one left
                        // raised by a seek back must not wobble down.
                        motion.scale.snap();
                        motion.lift.snap();
                        motion.glow.snap();
                    } else {
                        motion.scale.step(dt);
                        motion.lift.step(dt);
                        motion.glow.step(dt);
                        moving |= motion.scale.moving(0.0005);
                        moving |= motion.lift.moving(0.00005);
                        moving |= motion.glow.moving(0.002);
                    }
                    let font = if piece.small { &small } else { &lead };
                    let galley = ui.painter().layout_no_wrap(
                        piece.text.clone(),
                        font.clone(),
                        Color32::WHITE,
                    );
                    let scale = motion.scale.value;
                    let letter_lift = if piece.letter.is_some() { 2.0 } else { 1.0 };
                    let center = rect.min
                        + piece.at
                        + piece.size / 2.0
                        + vec2(0.0, motion.lift.value * fonts.lead * letter_lift);
                    let pos = center - galley.size() * scale / 2.0;
                    let glow_value = motion.glow.value.max(0.0);
                    let sized = shaped(&galley, scale, None);
                    if blur < 0.35 && glow_value > 0.01 {
                        // Light around the word.
                        let (radius, strength) = if piece.letter.is_some() {
                            ((4.0 + 8.0 * glow_value) * 0.3, glow_value.min(1.0) * 0.8)
                        } else {
                            ((4.0 + 2.0 * glow_value) * 0.3, (glow_value * 0.35).min(1.0))
                        };
                        for (shift, share) in glow_copies(radius * blur_scale.max(0.6), strength) {
                            add_text(
                                &mut shapes,
                                &sized,
                                pos + shift,
                                Some(Color32::WHITE),
                                share * alpha,
                            );
                        }
                    }
                    let (painted, color) = if edge > -SWEEP_EDGE && edge < 100.0 {
                        let color = |share: f32| {
                            super::lyrics::blend(dim, lit, lit_at(share * 100.0, edge))
                        };
                        (shaped(&galley, scale, Some(&color)), None)
                    } else {
                        (sized, Some(if edge >= 100.0 { lit } else { dim }))
                    };
                    for (shift, share) in &copies {
                        add_text(&mut shapes, &painted, pos + *shift, color, share * alpha);
                    }
                }
            }
            Body::Dots { right } => {
                let dots = &mut state.dots[index];
                moving |= draw_dots(
                    &mut shapes,
                    dots,
                    entry.timed,
                    position_ms,
                    rect,
                    *right,
                    fonts.lead,
                    Color32::WHITE.gamma_multiply(alpha.min(1.0)),
                    playing,
                    dt,
                    reduced,
                    heights[index] / entry.height.max(1.0),
                );
            }
        }
    }
    painter.extend(shapes);

    if moving {
        ctx.request_repaint();
    }
    ctx.data_mut(|data| data.insert_temp(id, state));
    shown
}

/// Where a piece's springs head at `position_ms`, and its sweep's edge.
fn piece_goals(piece: &Piece, position_ms: u32) -> (f32, f32, f32, f32) {
    let span = piece.end_ms.saturating_sub(piece.start_ms).max(1) as f32;
    let progress = ((position_ms as f32 - piece.start_ms as f32) / span).clamp(0.0, 1.0);
    match piece.letter {
        None => {
            let edge = if position_ms < piece.start_ms {
                -SWEEP_EDGE
            } else if position_ms >= piece.end_ms {
                100.0
            } else {
                sweep(progress)
            };
            (
                spline(&WORD_SCALE, progress),
                spline(&WORD_LIFT, progress),
                spline(&WORD_GLOW, progress),
                edge,
            )
        }
        Some((letter, count)) => {
            let share = span / count as f32;
            let from = piece.start_ms as f32 + share * letter as f32;
            let own = ((position_ms as f32 - from) / share).clamp(0.0, 1.0);
            // The light stays on each letter until the whole word ends.
            let to_end = ((position_ms as f32 - from) / (piece.end_ms as f32 - from).max(1.0))
                .clamp(0.0, 1.0);
            let glow = if position_ms < piece.start_ms || position_ms >= piece.end_ms {
                0.0
            } else {
                spline(&WORD_GLOW, to_end).min(1.0)
            };
            let edge = if (position_ms as f32) < from {
                -SWEEP_EDGE
            } else if own >= 1.0 {
                100.0
            } else {
                -SWEEP_EDGE + (100.0 + SWEEP_EDGE) * ease_sin_out(own)
            };
            (
                spline(&LETTER_SCALE, own),
                spline(&LETTER_LIFT, own),
                glow,
                edge,
            )
        }
    }
}

/// Draws the three dots of an instrumental gap. Returns whether they move.
#[allow(clippy::too_many_arguments)]
fn draw_dots(
    shapes: &mut Vec<egui::Shape>,
    dots: &mut [DotMotion; 3],
    timed: Timed,
    position_ms: u32,
    rect: Rect,
    right: bool,
    size: f32,
    color: Color32,
    playing: bool,
    dt: f32,
    reduced: bool,
    open: f32,
) -> bool {
    let start = timed.start_ms as f32;
    let end = timed.end_ms as f32;
    let lit_until = (end - DOTS_POP_MS as f32).max(start + 1.0);
    let third = (lit_until - start) / 3.0;
    let now = position_ms as f32;
    let active = timed.start_ms <= position_ms && position_ms < timed.end_ms;
    // Paused, the dots stand still and need no frames.
    let mut moving = active && playing;
    // The group breathes while the gap plays and pops away as it ends.
    let pop = ((now - lit_until) / DOTS_POP_MS as f32).clamp(0.0, 1.0);
    let breath = 1.0 + 0.04 * ((now / 1_000.0) * std::f32::consts::TAU / 2.5).sin();
    let (group_scale, group_alpha) = if pop < 0.6 {
        (breath * (1.0 + 0.2 * ease_sin_out(pop / 0.6)), 1.0)
    } else {
        let gone = (pop - 0.6) / 0.4;
        (1.2 * (1.0 - gone), 1.0 - gone)
    };
    let radius = size * 0.16;
    let step = radius * 3.0;
    let width = step * 2.0 + radius * 2.0;
    let left = if right {
        rect.right() - width
    } else {
        rect.left()
    };
    let group_center = pos2(left + width / 2.0, rect.center().y);
    for (n, dot) in dots.iter_mut().enumerate() {
        let from = start + third * n as f32;
        let progress = ((now - from) / third.max(1.0)).clamp(0.0, 1.0);
        dot.scale.goal = spline(&DOT_SCALE, progress);
        dot.lift.goal = spline(&DOT_LIFT, progress);
        dot.glow.goal = spline(&DOT_GLOW, progress);
        dot.opacity.goal = spline(&DOT_OPACITY, progress);
        for spring in [
            &mut dot.scale,
            &mut dot.lift,
            &mut dot.glow,
            &mut dot.opacity,
        ] {
            if reduced || !active {
                spring.snap();
            } else {
                spring.step(dt);
                moving |= spring.moving(0.001);
            }
        }
        let center = pos2(
            left + radius + step * n as f32,
            rect.center().y + dot.lift.value * size,
        );
        let center = group_center + (center - group_center) * group_scale * open;
        let r = radius * dot.scale.value * group_scale * open;
        if r <= 0.1 {
            continue;
        }
        let alpha = (dot.opacity.value * group_alpha).clamp(0.0, 1.0);
        let glow = dot.glow.value.clamp(0.0, 1.0);
        if glow > 0.01 {
            let blur = (4.0 + 6.0 * glow) * 0.5;
            for ring in 1..=3 {
                let spread = blur * ring as f32 / 3.0;
                shapes.push(egui::Shape::circle_filled(
                    center,
                    r + spread,
                    color.gamma_multiply(glow * 0.9 * alpha * 0.12),
                ));
            }
        }
        shapes.push(egui::Shape::circle_filled(
            center,
            r,
            color.gamma_multiply(alpha),
        ));
    }
    moving
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{Line, Lyrics, Word};

    fn word(start_ms: u32, end_ms: u32, text: &str) -> Word {
        Word {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    fn line(at: u32, end: u32, text: &str) -> Line {
        Line {
            at_ms: Some(at),
            text: text.into(),
            words: vec![word(at, end, text)],
            end_ms: Some(end),
            ..Line::default()
        }
    }

    /// A spring lets go of its old value smoothly and settles on its goal,
    /// whatever the frame rate: a frame of 50 ms lands where five of 10 do.
    #[test]
    fn a_spring_settles_on_its_goal_alike_at_any_frame_rate() {
        for (frequency, damping) in [(0.88, 0.64), (1.45, 0.52), (2.1, 1.0)] {
            let mut slow = Spring::new(0.0, frequency, damping);
            let mut fast = slow;
            slow.goal = 1.0;
            fast.goal = 1.0;
            for _ in 0..40 {
                slow.step(0.05);
                for _ in 0..5 {
                    fast.step(0.01);
                }
                assert!((slow.value - fast.value).abs() < 1e-3);
            }
            assert!((slow.value - 1.0).abs() < 0.01, "{frequency} {damping}");
            assert!(!slow.moving(0.01));
            assert_eq!(slow.value, 1.0);
        }
    }

    /// The critically damped row spring never passes its goal.
    #[test]
    fn the_rows_never_overshoot() {
        let mut row = Spring::new(0.0, SCROLL_HZ, 1.0);
        row.goal = 500.0;
        for _ in 0..120 {
            row.step(1.0 / 60.0);
            assert!(row.value <= 500.0 + 1e-3);
        }
    }

    /// The curves go through their points and stay flat past the ends.
    #[test]
    fn a_spline_goes_through_its_points() {
        for curve in [
            &WORD_SCALE[..],
            &WORD_LIFT,
            &WORD_GLOW,
            &LETTER_SCALE,
            &DOT_OPACITY,
        ] {
            for &(t, value) in curve {
                assert!((spline(curve, t) - value).abs() < 1e-5);
            }
            assert_eq!(spline(curve, -1.0), curve[0].1);
            assert_eq!(spline(curve, 2.0), curve[curve.len() - 1].1);
        }
        // A sung word grows past its size and comes back to it.
        assert!(spline(&WORD_SCALE, 0.7) > 1.0);
        assert!(spline(&WORD_SCALE, 0.2) > 0.95 && spline(&WORD_SCALE, 0.2) < 1.04);
    }

    /// Dots stand in for a long first wait and for long gaps between lines,
    /// and never for a short breath.
    #[test]
    fn dots_fill_long_gaps_only() {
        let lyrics = Lyrics {
            lines: vec![
                line(5_000, 7_000, "One"),
                line(8_000, 9_000, "Two"),
                Line {
                    at_ms: Some(9_500),
                    ..Line::default()
                },
                line(15_000, 16_000, "Three"),
            ],
            synced: true,
            instrumental: false,
        };
        let shown: Vec<_> = entries(&lyrics)
            .iter()
            .map(|timed| (timed.entry, timed.start_ms, timed.end_ms))
            .collect();
        assert_eq!(
            shown,
            vec![
                (Entry::Dots, 0, 5_000),
                (Entry::Line(0), 5_000, 7_000),
                (Entry::Line(1), 8_000, 9_000),
                (Entry::Dots, 9_000, 15_000),
                (Entry::Line(3), 15_000, 16_000),
            ]
        );
        let timed = entries(&lyrics);
        assert_eq!(active_entry(&timed, 100, true), Some(0));
        assert_eq!(active_entry(&timed, 7_500, true), Some(1));
        assert_eq!(active_entry(&timed, 9_200, true), Some(3));
        assert_eq!(active_entry(&timed, 15_000, true), Some(4));
    }

    /// Each row below the sung one waits a little longer than the one
    /// above it, by less each time.
    #[test]
    fn the_cascade_waits_less_with_each_row() {
        assert_eq!(cascade_delay(0), 0.0);
        assert!((cascade_delay(1) - 42.0).abs() < 1e-9);
        assert!((cascade_delay(2) - 79.8).abs() < 1e-9);
        assert!(cascade_delay(100) < 420.0);
    }

    /// A phrase timed as one breaks between its words, and a word wider
    /// than a row between its letters, each piece keeping its share of the
    /// time, while a word that fits stays whole.
    #[test]
    fn what_is_wider_than_a_row_breaks() {
        let by_letter = |text: &str| text.chars().count() as f32;
        let cut = |text: &str, width: f32| -> Vec<(String, u32, u32)> {
            breakable(&[word(1_000, 2_000, text)], width, by_letter)
                .into_iter()
                .map(|word| (word.text, word.start_ms, word.end_ms))
                .collect()
        };
        assert_eq!(cut("whole ", 10.0), [("whole ".to_string(), 1_000, 2_000)]);
        assert_eq!(
            cut("ab cd", 10.0),
            [
                ("ab ".to_string(), 1_000, 1_600),
                ("cd".to_string(), 1_600, 2_000)
            ]
        );
        let kanji = cut("\u{541b}\u{304c}\u{3044}\u{306a}", 3.0);
        assert_eq!(kanji.len(), 4);
        assert_eq!((kanji[1].1, kanji[1].2), (1_250, 1_500));
        // Letters that join are shaped together and stay whole.
        assert_eq!(cut("\u{0939}\u{093f}\u{0928}", 1.0).len(), 1);
    }

    /// The sweep lights a word from its left edge to its right one.
    #[test]
    fn the_sweep_lights_a_word_from_left_to_right() {
        assert_eq!(lit_at(0.0, sweep(0.0)), 0.0);
        assert_eq!(lit_at(100.0, sweep(1.0)), 1.0);
        let half = sweep(0.5);
        assert_eq!(lit_at(10.0, half), 1.0);
        assert_eq!(lit_at(90.0, half), 0.0);
    }

    /// A syllable held for a second or more rises letter by letter, each in
    /// its turn, and every letter is lit once the syllable ends.
    #[test]
    fn a_held_syllable_rises_letter_by_letter() {
        let letter = |n| Piece {
            text: "o".into(),
            at: Vec2::ZERO,
            size: Vec2::ZERO,
            small: false,
            start_ms: 1_000,
            end_ms: 2_200,
            letter: Some((n, 3)),
        };
        // 400 ms each: at 1 500 the first is done and the second sung.
        let (_, _, _, first) = piece_goals(&letter(0), 1_500);
        let (scale, _, _, second) = piece_goals(&letter(1), 1_500);
        let (_, _, _, third) = piece_goals(&letter(2), 1_500);
        assert_eq!(first, 100.0);
        assert!(second > -SWEEP_EDGE && second < 100.0);
        assert!(scale > 0.95);
        assert_eq!(third, -SWEEP_EDGE);
        for n in 0..3 {
            assert_eq!(piece_goals(&letter(n), 2_200).3, 100.0);
        }
    }
}
