//! The lyrics' settings button and its menu, and the window that keeps the
//! listener's own TTML lyrics: adding a file for the playing song, playing
//! a song that has one, saving a copy of it and deleting it.

use std::borrow::Cow;
use std::time::Duration;

use egui::{Align, Color32, Layout};

use crate::app::App;
use crate::i18n::{Locale, gettext};
use crate::lyrics::own::Entry;
use crate::model::{Action, Dialog};
use crate::settings::{LyricsStyle, LyricsTiming};
use crate::theme::{self, Icon, Palette};

use super::widgets;

/// How many songs the window lists before it offers a search.
const SEARCH_FROM: usize = 6;
/// How long a first click on Delete waits for the second, in seconds, and
/// how soon the second counts, so a double click deletes nothing.
const CONFIRM_FOR: f64 = 4.0;
const CONFIRM_FROM: f64 = 0.4;

/// The lyrics styles with their names, in the order they are offered.
pub(super) fn styles(locale: Locale) -> [(LyricsStyle, Cow<'static, str>); 2] {
    [
        (
            LyricsStyle::Spotify,
            // Translators: A style of the lyrics' animation, the way Spotify's own apps show them. "Spotify" is a name.
            gettext(locale, "Spotify style"),
        ),
        (
            LyricsStyle::Apple,
            // Translators: A style of the lyrics' animation, the way Apple Music shows them. "Apple Music" is a name.
            gettext(locale, "Apple Music style"),
        ),
    ]
}

/// The timings of the lyrics with their names, in the order they are offered.
pub(super) fn timings(locale: Locale) -> [(LyricsTiming, Cow<'static, str>); 3] {
    [
        (
            LyricsTiming::Auto,
            // Translators: A choice of lyrics timing: the app picks between line by line and word by word.
            gettext(locale, "Automatic"),
        ),
        (
            LyricsTiming::Line,
            // Translators: A choice of lyrics timing: a whole line lights up at a time.
            gettext(locale, "Line by line"),
        ),
        (
            LyricsTiming::Word,
            // Translators: A choice of lyrics timing: each word lights up as it is sung.
            gettext(locale, "Word by word"),
        ),
    ]
}

/// What the upload button says: a song that has a file gets a new one.
fn upload_label(locale: Locale, replaces: bool) -> Cow<'static, str> {
    if replaces {
        // Translators: A button. Picks another TTML lyrics file for a song that already has one. TTML is a file format.
        gettext(locale, "Replace TTML…")
    } else {
        // Translators: A button. Picks a TTML lyrics file on this computer for the playing song. TTML is a file format.
        gettext(locale, "Upload TTML…")
    }
}

/// What the listener's own files are for.
pub(super) fn about(locale: Locale) -> Cow<'static, str> {
    gettext(
        locale,
        // Translators: TTML is a file format for timed lyrics.
        "Use your own TTML files for songs. They stay on this computer and come before any other lyrics.",
    )
}

/// The button that opens the lyrics' settings, with its menu.
pub(super) fn button(app: &mut App, ui: &mut egui::Ui, size: f32, color: Color32, hover: Color32) {
    let locale = app.locale;
    let response = theme::icon_button(
        ui,
        Icon::Settings,
        size,
        color,
        hover,
        &gettext(locale, "Lyrics settings"),
    );
    let palette = app.palette;
    let both_timings = app.lyrics_have_both_timings();
    let song = app.own_lyrics_song();
    let replaces = song
        .as_ref()
        .is_some_and(|now| app.own_lyrics_for(now).is_some());
    fastframe_ui::Menu::new()
        .min_width(220.0)
        .max_width(320.0)
        .placement(fastframe_ui::PopoverPlacement::BottomEnd)
        .show(&response, |ui| {
            ui.label(gettext(locale, "Lyrics animation"));
            for (style, label) in styles(locale) {
                let item = fastframe_ui::MenuItem::new(label)
                    .checked(app.settings.lyrics_style == style)
                    .keep_open();
                if ui.add(item).clicked() {
                    app.actions.push(Action::SetLyricsStyle(style));
                }
            }
            widgets::menu_separator(ui, &palette);
            ui.label(gettext(locale, "Lyrics timing"));
            // A song with only one of them leaves nothing to choose.
            for (timing, label) in timings(locale) {
                let item = fastframe_ui::MenuItem::new(label)
                    .checked(app.settings.lyrics_timing == timing)
                    .disabled(!both_timings)
                    .keep_open();
                if ui.add(item).clicked() {
                    app.actions.push(Action::SetLyricsTiming(timing));
                }
            }
            widgets::menu_separator(ui, &palette);
            if widgets::menu_item_enabled(
                ui,
                &palette,
                Some(Icon::Plus),
                &upload_label(locale, replaces),
                song.is_some(),
            ) {
                app.actions.push(Action::UploadOwnLyrics);
            }
            if widgets::menu_item(
                ui,
                &palette,
                Some(Icon::ListMusic),
                &gettext(locale, "Your TTML lyrics"),
            ) {
                app.actions.push(Action::ShowDialog(Dialog::OwnLyrics));
            }
        });
}

/// Offers to upload a file where a song has no lyrics.
pub(super) fn offer_upload(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    if app.own_lyrics_song().is_none() {
        return;
    }
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        if theme::pill_button(ui, palette, &upload_label(app.locale, false), false).clicked() {
            app.actions.push(Action::UploadOwnLyrics);
        }
    });
}

/// Some quiet text, on as many lines as it needs.
fn note(ui: &mut egui::Ui, palette: &Palette, text: &str, size: f32) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .font(theme::regular(size))
                .color(palette.secondary),
        )
        .wrap(),
    );
}

/// A song's cover, title and artists, with `controls` against the far side,
/// laid from right to left.
fn song_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    image: Option<&str>,
    title: &str,
    artist: &str,
    playing: bool,
    controls: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        widgets::cover(ui, palette, image, 40.0, 4.0, Icon::Music);
        ui.add_space(4.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            controls(ui);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.add_space(5.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                let color = if playing {
                    palette.accent
                } else {
                    palette.text
                };
                for (text, font, color) in [
                    (title, theme::medium(14.0), color),
                    (artist, theme::regular(12.0), palette.secondary),
                ] {
                    if !text.is_empty() {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).font(font).color(color))
                                .truncate(),
                        );
                    }
                }
            });
        });
    });
}

/// The entries whose song `query` names, the playing song's first.
fn listed<'a>(entries: &'a [Entry], query: &str, playing: Option<&str>) -> Vec<&'a Entry> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<&Entry> = entries
        .iter()
        .filter(|entry| {
            query.is_empty()
                || [&entry.title, &entry.artist, &entry.album]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query))
        })
        .collect();
    // A stable sort, so the others stay newest first.
    found.sort_by_key(|entry| playing != Some(entry.uri.as_str()));
    found
}

/// The window of the listener's own TTML lyrics.
pub(super) fn dialog(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    theme::text(
        ui,
        gettext(locale, "Your TTML lyrics"),
        theme::bold(20.0),
        palette.text,
    );
    ui.add_space(8.0);
    note(ui, &palette, &about(locale), 14.0);
    ui.add_space(14.0);

    // The playing song, and the way to give it a file.
    let playing = match app.own_lyrics_song() {
        Some(now) => {
            let own = app.own_lyrics_for(&now).map(|entry| entry.uri.clone());
            let art = now.art_small.as_deref().or(now.art_url.as_deref());
            let mut upload = false;
            song_row(ui, &palette, art, &now.title, &now.subtitle, true, |ui| {
                let label = upload_label(locale, own.is_some());
                upload = theme::pill_button(ui, &palette, &label, true).clicked();
            });
            if upload {
                app.actions.push(Action::UploadOwnLyrics);
            }
            own
        }
        None => {
            note(
                ui,
                &palette,
                &gettext(locale, "Play a song to upload a TTML file for it."),
                13.0,
            );
            None
        }
    };
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(10.0);

    let entries = app.own_lyrics.entries();
    let query = if entries.len() >= SEARCH_FROM {
        let id = egui::Id::unique("own-lyrics-search");
        let mut query = ui
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_default();
        super::dialogs::text_field(
            ui,
            &palette,
            locale,
            "own-lyrics-search-field",
            &mut query,
            &gettext(locale, "Search"),
            false,
        );
        ui.data_mut(|data| data.insert_temp(id, query.clone()));
        ui.add_space(8.0);
        query
    } else {
        String::new()
    };
    let found = listed(entries, &query, playing.as_deref());
    let mut chosen = None;
    if found.is_empty() {
        let text = if entries.is_empty() {
            gettext(locale, "You have not uploaded any TTML files yet.")
        } else {
            gettext(locale, "No matches.")
        };
        note(ui, &palette, &text, 13.0);
    } else {
        let room = (ui.ctx().content_rect().height() * 0.4).max(160.0);
        egui::ScrollArea::vertical()
            .id_salt("own-lyrics-list")
            .max_height(room)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in found {
                    ui.push_id(&entry.uri, |ui| {
                        let current = playing.as_deref() == Some(entry.uri.as_str());
                        if let Some(action) = entry_row(ui, &palette, locale, entry, current) {
                            chosen = Some(action);
                        }
                    });
                }
            });
    }
    app.actions.extend(chosen);
    ui.add_space(18.0);
    super::dialogs::buttons(ui, |ui| {
        if theme::pill_button(ui, &palette, &gettext(locale, "Done"), true).clicked() {
            app.actions.push(Action::CloseDialog);
        }
    });
}

/// One song of the window, and what was chosen for it.
fn entry_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    entry: &Entry,
    playing: bool,
) -> Option<Action> {
    let mut chosen = None;
    song_row(
        ui,
        palette,
        entry.image.as_deref(),
        &entry.title,
        &entry.artist,
        playing,
        |ui| {
            // The bar the list scrolls with lies over its right edge.
            ui.add_space(10.0);
            // Which song a first click on Delete was for, and when.
            let id = egui::Id::unique("own-lyrics-delete");
            let now = ui.input(|input| input.time);
            let armed = ui
                .data(|data| data.get_temp::<(String, f64)>(id))
                .filter(|(uri, at)| *uri == entry.uri && now - at < CONFIRM_FOR)
                .map(|(_, at)| at);
            if let Some(at) = armed {
                if theme::pill_button(ui, palette, &gettext(locale, "Delete"), true).clicked()
                    && now - at > CONFIRM_FROM
                {
                    ui.data_mut(|data| data.remove::<(String, f64)>(id));
                    chosen = Some(Action::DeleteOwnLyrics(entry.uri.clone()));
                }
                ui.ctx().request_repaint_after(Duration::from_secs_f64(
                    (at + CONFIRM_FOR - now).max(0.0),
                ));
            } else if theme::icon_button(
                ui,
                Icon::Trash,
                16.0,
                palette.secondary,
                palette.danger,
                &gettext(locale, "Delete"),
            )
            .clicked()
            {
                ui.data_mut(|data| data.insert_temp(id, (entry.uri.clone(), now)));
                ui.ctx().request_repaint();
            }
            if theme::icon_button(
                ui,
                Icon::Copy,
                16.0,
                palette.secondary,
                palette.text,
                // Translators: Saves a copy of a TTML lyrics file to a folder the listener picks.
                &gettext(locale, "Save a copy…"),
            )
            .clicked()
            {
                chosen = Some(Action::CopyOwnLyrics(entry.uri.clone()));
            }
            if theme::icon_button(
                ui,
                Icon::Play,
                16.0,
                palette.secondary,
                palette.text,
                &gettext(locale, "Play"),
            )
            .clicked()
            {
                chosen = Some(Action::PlayUris {
                    uris: vec![entry.uri.clone()],
                    index: 0,
                });
            }
        },
    );
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_playing_song_leads_and_a_search_reads_names() {
        let entry = |uri: &str, title: &str, artist: &str| Entry {
            uri: uri.into(),
            title: title.into(),
            artist: artist.into(),
            ..Entry::default()
        };
        let entries = [
            entry("a", "Alpha", "First"),
            entry("b", "Beta", "Second"),
            entry("c", "Gamma", "First"),
        ];
        let uris = |query: &str, playing: Option<&str>| -> Vec<String> {
            listed(&entries, query, playing)
                .iter()
                .map(|entry| entry.uri.clone())
                .collect()
        };
        assert_eq!(uris("", None), ["a", "b", "c"]);
        assert_eq!(uris("", Some("c")), ["c", "a", "b"]);
        assert_eq!(uris(" first ", Some("c")), ["c", "a"]);
        assert_eq!(uris("beta", Some("c")), ["b"]);
        assert!(uris("nothing", None).is_empty());
    }
}
