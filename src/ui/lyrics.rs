//! The words of the playing track, in a side panel that follows the song.

use egui::{Align, Color32, Frame, Layout, Margin, Rect, Sense, UiBuilder, pos2, vec2};

use crate::app::App;
use crate::i18n::{gettext, pgettext};
use crate::model::{Action, Loadable};
use crate::settings::LyricsStyle;
use crate::theme::{self, Icon};

use super::widgets;

const LINE_SIZE: f32 = 21.0;
const LINE_GAP: f32 = 14.0;
/// The gap between lines in full screen, wider than the panel's.
const FULLSCREEN_LINE_GAP: f32 = 27.0;
/// Where the line being sung sits, as a fraction of the visible lyrics from
/// the top: high up, so the lines to come fill most of the view.
const SUNG_LINE_AT: f32 = 0.2;

/// Asks for the next frame the lyrics need while the song plays: every
/// frame while a word is being sung, so it fills smoothly, otherwise when
/// the next line or word starts.
fn wake_for_next_change(
    ui: &egui::Ui,
    lyrics: &crate::lyrics::Lyrics,
    now: &crate::app::NowPlaying,
) {
    if !now.playing {
        return;
    }
    if lyrics.singing(now.position_ms) {
        ui.ctx().request_repaint();
    } else if let Some(next) = lyrics.next_change(now.position_ms) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(u64::from(
                next - now.position_ms,
            )));
    }
}

/// How far the shown clock may drift from the reported one before it
/// jumps to it, as a seek or a skipped stall does.
const CLOCK_SNAP_MS: f64 = 1_200.0;
/// How quickly the shown clock takes up the reported one's small
/// corrections, a share a second.
const CLOCK_CATCH_UP: f64 = 3.0;

/// The lyrics' clock as last shown.
#[derive(Clone, Default)]
struct LyricsClock {
    uri: String,
    shown_ms: f64,
    at: f64,
}

/// The song's position for the lyrics: it runs on its own between reports
/// and takes up small corrections gradually, never stepping back. A song
/// played elsewhere is known only from Spotify's answers, each a few
/// hundred milliseconds off in either direction, and following them as
/// they come makes the sung line flicker back to the one before. A seek,
/// a pause or a new song is taken at once.
fn lyrics_clock(ui: &egui::Ui, now: &crate::app::NowPlaying) -> u32 {
    let ctx = ui.ctx();
    let id = egui::Id::unique("lyrics-clock");
    let time = ctx.input(|input| input.time);
    let mut clock = ctx
        .data(|data| data.get_temp::<LyricsClock>(id))
        .unwrap_or_default();
    let reported = f64::from(now.position_ms);
    // While a song is still loading, its position stands still: the
    // clock waits with it instead of running ahead.
    let shown = if clock.uri != now.uri || !now.playing || now.loading {
        reported
    } else {
        let dt = (time - clock.at).clamp(0.0, 2.0);
        let predicted = clock.shown_ms + dt * 1_000.0;
        let error = reported - predicted;
        if error.abs() > CLOCK_SNAP_MS {
            reported
        } else {
            (predicted + error * (dt * CLOCK_CATCH_UP).min(1.0)).max(clock.shown_ms)
        }
    };
    clock.uri.clone_from(&now.uri);
    clock.shown_ms = shown;
    clock.at = time;
    ctx.data_mut(|data| data.insert_temp(id, clock));
    let limit = if now.duration_ms > 0 {
        f64::from(now.duration_ms)
    } else {
        f64::from(u32::MAX)
    };
    shown.clamp(0.0, limit).round() as u32
}

/// Draws the lines of the playing song in the style the listener chose.
/// `name` tells the views apart, and each style keeps its own place in one.
fn show_lines(
    app: &App,
    ui: &mut egui::Ui,
    name: &'static str,
    lyrics: &crate::lyrics::Lyrics,
    now: &crate::app::NowPlaying,
    following: bool,
    style: &super::spotify_lyrics::Style,
) -> super::spotify_lyrics::Shown {
    let id = egui::Id::unique(name);
    match app.settings.lyrics_style {
        LyricsStyle::Spotify => {
            super::spotify_lyrics::show(ui, id, &now.uri, lyrics, now.position_ms, following, style)
        }
        LyricsStyle::Apple => super::apple_lyrics::show(
            ui,
            id.with("apple"),
            &now.uri,
            lyrics,
            now.position_ms,
            now.playing,
            following,
            &super::apple_lyrics::Style {
                size: style.size,
                gap: style.gap,
                anchor: style.anchor,
                margin: style.margin,
                edge_fade: style.fade_into.is_some(),
                interactive: style.interactive,
            },
        ),
    }
}

pub(super) fn blend(from: egui::Color32, to: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    egui::Color32::from(egui::Rgba::from(from) * (1.0 - t) + egui::Rgba::from(to) * t)
}

/// Draws the panel sliding toward shown or hidden, as it is set to be.
pub(super) fn side_panel_sliding(app: &mut App, ui: &mut egui::Ui) {
    let wanted = app.show_lyrics_panel;
    draw_panel(app, ui, wanted);
}

fn draw_panel(app: &mut App, ui: &mut egui::Ui, wanted: bool) {
    let palette = app.palette;
    let fit = super::yielding_panel(
        ui,
        "lyrics-panel",
        theme::SIDE_PANEL_MIN_WIDTH..=640.0,
        app.settings.lyrics_width,
        ui.available_width() - super::topbar::least_width(ui.ctx()),
    );
    let panel = egui::Panel::right("lyrics-panel")
        .resizable(true)
        .default_size(app.settings.lyrics_width)
        .size_range(fit.range.clone())
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(palette.panel)
                .inner_margin(Margin::symmetric(12, 12)),
        );
    // The panel slides in and out instead of appearing at once.
    let mut shown = wanted;
    let response = panel
        .drag_to_open(false)
        .show_collapsible(ui, &mut shown, |ui| {
            paint_panel_backdrop(app, ui);
            super::arriving(ui, "right-panel", 1, |ui| {
                let window_controls = super::window_controls_reservation(
                    ui.ctx(),
                    app.show_queue_panel,
                    app.show_lyrics_panel,
                    ui.available_width(),
                );
                ui.add_space(window_controls.lyrics_top);
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    theme::text(
                        ui,
                        gettext(app.locale, "Lyrics"),
                        theme::bold(18.0),
                        palette.text,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::icon_button(
                            ui,
                            Icon::X,
                            18.0,
                            palette.secondary,
                            palette.text,
                            &gettext(app.locale, "Close"),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::ToggleLyricsPanel);
                        }
                        // Fills the window; the view offers the whole screen.
                        if theme::icon_button(
                            ui,
                            Icon::Expand,
                            18.0,
                            palette.secondary,
                            palette.text,
                            &gettext(app.locale, "Fill the window with lyrics"),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::ExpandLyrics);
                        }
                        super::own_lyrics::button(app, ui, 18.0, palette.secondary, palette.text);
                        let loaded = matches!(&app.lyrics, Loadable::Loaded(Some(_)));
                        if loaded
                            && !app.lyrics_following
                            && theme::pill_button(
                                ui,
                                &palette,
                                &pgettext(app.locale, "lyrics", "Follow"),
                                false,
                            )
                            .clicked()
                        {
                            app.lyrics_following = true;
                            app.lyrics_line_shown = None;
                        }
                    });
                });
                ui.add_space(8.0);
                contents(app, ui);
            });
        });
    // Dragged narrower than it can be, the panel closes.
    if wanted && !shown {
        app.actions.push(Action::ToggleLyricsPanel);
    }
    let Some(response) = response else {
        return;
    };
    // Mid-slide the panel draws narrower than it is, which is no width
    // anyone chose.
    if !super::panel_settled(ui, "lyrics-panel", shown) {
        return;
    }
    let current_width = response.response.rect.width();
    if (app.settings.lyrics_width - current_width).abs() > 1.0
        && super::panel_width_chosen(ui, "lyrics-panel", &fit)
    {
        app.settings.lyrics_width = current_width;
        app.actions.push(Action::SettingsChanged);
    }
}

/// How long the wash takes to turn to the next song's colour.
const WASH_SECONDS: f32 = 0.9;
/// How tall the fades at the top and bottom of the lines are.
const EDGE_FADE_TOP: f32 = 22.0;
const EDGE_FADE_BOTTOM: f32 = 48.0;

/// The panel's wash, top and bottom, as last painted, for the fades at
/// the edges of the lines to match.
#[derive(Clone, Copy)]
struct Wash {
    rect: Rect,
    top: Color32,
    bottom: Color32,
}

impl Wash {
    fn id() -> egui::Id {
        egui::Id::unique("lyrics-panel-wash")
    }

    fn at(&self, y: f32) -> Color32 {
        let t = ((y - self.rect.top()) / self.rect.height().max(1.0)).clamp(0.0, 1.0);
        blend(self.top, self.bottom, t)
    }
}

/// The colour the lyrics sit on, as in Spotify's own apps: deep and taken
/// from the playing cover, turning slowly to the next song's.
fn spotify_backdrop(app: &mut App, ctx: &egui::Context) -> Color32 {
    let art = app
        .now_playing()
        .and_then(|now| now.art_small.or(now.art_url));
    let target = super::spotify_lyrics::backdrop_color(app.tint_for(art.as_deref()));
    let seconds = crate::motion::seconds(ctx, WASH_SECONDS);
    let id = egui::Id::unique("spotify-lyrics-backdrop");
    let channel = |index: usize, value: u8| {
        ctx.animate_value_with_time(id.with(index), f32::from(value), seconds)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(
        channel(0, target.r()),
        channel(1, target.g()),
        channel(2, target.b()),
    )
}

/// Fills the lyrics panel with the colour the lyrics sit on.
pub(super) fn paint_panel_backdrop(app: &mut App, ui: &egui::Ui) {
    let color = spotify_backdrop(app, ui.ctx());
    // The frame's margin is outside the contents; the colour fills it too.
    let rect = ui.max_rect().expand(12.0);
    let wash = Wash {
        rect,
        top: color,
        bottom: color,
    };
    ui.painter()
        .add(widgets::vertical_gradient(rect, wash.top, wash.bottom));
    ui.data_mut(|data| data.insert_temp(Wash::id(), wash));
}

/// Fades the lines into the wash at the top and bottom of `view`, so they
/// come and go softly instead of being cut.
fn paint_edge_fades(ui: &egui::Ui, view: Rect) {
    let Some(wash) = ui.data(|data| data.get_temp::<Wash>(Wash::id())) else {
        return;
    };
    let top = Rect::from_min_size(view.min, vec2(view.width(), EDGE_FADE_TOP));
    ui.painter().add(widgets::vertical_gradient(
        top,
        wash.at(top.top()),
        Color32::TRANSPARENT,
    ));
    let bottom = Rect::from_min_max(
        pos2(view.left(), view.bottom() - EDGE_FADE_BOTTOM),
        view.max,
    );
    ui.painter().add(widgets::vertical_gradient(
        bottom,
        Color32::TRANSPARENT,
        wash.at(bottom.bottom()),
    ));
}

/// How tall the lines of the Now playing view's lyrics card are, and the
/// room they get.
const CARD_LINE_SIZE: f32 = 19.0;
const CARD_LINE_GAP: f32 = 9.0;
const CARD_BODY: f32 = 150.0;

/// The lyrics card of the queue panel's Now playing view, as Spotify's own:
/// set on the cover's colour, the sung line at the top in white, the lines
/// to come darker under it, each lighting up as a whole when its turn
/// comes, or in Apple Music's style when that is chosen, through the same
/// renderers as the lyrics panel. A click opens the lyrics panel; its
/// buttons fill the window and open the lyrics' settings.
pub(super) fn lyrics_card(app: &mut App, ui: &mut egui::Ui) {
    let backdrop = spotify_backdrop(app, ui.ctx());
    let width = ui.available_width();
    let header = 46.0;
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, header + CARD_BODY + 14.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered(),
        crate::motion::seconds(ui.ctx(), 0.15),
    );
    let fill = blend(backdrop, Color32::WHITE, hover * 0.06);
    ui.painter().rect_filled(rect, 12.0, fill);
    ui.painter().text(
        rect.left_top() + vec2(16.0, 15.0),
        egui::Align2::LEFT_TOP,
        gettext(app.locale, "Lyrics"),
        theme::bold(15.0),
        Color32::WHITE,
    );
    let button = Rect::from_min_size(rect.right_top() + vec2(-44.0, 8.0), vec2(32.0, 32.0));
    let mut button_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(button)
            .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
    );
    if theme::icon_button(
        &mut button_ui,
        Icon::Expand,
        16.0,
        Color32::WHITE.gamma_multiply(0.7),
        Color32::WHITE,
        &gettext(app.locale, "Fill the window with lyrics"),
    )
    .clicked()
    {
        app.actions.push(Action::ExpandLyrics);
    } else if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        app.actions.push(Action::ToggleLyricsPanel);
    }
    let mut settings_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(button.translate(vec2(-34.0, 0.0)))
            .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
    );
    super::own_lyrics::button(
        app,
        &mut settings_ui,
        16.0,
        Color32::WHITE.gamma_multiply(0.7),
        Color32::WHITE,
    );
    let body = Rect::from_min_max(
        rect.left_top() + vec2(16.0, header),
        rect.right_bottom() - vec2(16.0, 14.0),
    );
    let quiet_message = |ui: &egui::Ui, text: String| {
        ui.painter().text(
            body.left_top() + vec2(0.0, 4.0),
            egui::Align2::LEFT_TOP,
            text,
            theme::bold(CARD_LINE_SIZE),
            Color32::WHITE.gamma_multiply(0.6),
        );
    };
    let Some(mut now) = app.now_playing() else {
        return;
    };
    let lyrics = match &app.lyrics {
        Loadable::Loaded(Some(lyrics)) if !lyrics.instrumental => app.lyrics_as_timed(lyrics),
        Loadable::Loaded(Some(_)) => {
            return quiet_message(ui, gettext(app.locale, "Instrumental").into());
        }
        Loadable::Loaded(None) => {
            return quiet_message(ui, gettext(app.locale, "No lyrics").into());
        }
        Loadable::Failed(_) => {
            return quiet_message(ui, gettext(app.locale, "Couldn't load the lyrics").into());
        }
        Loadable::NotLoaded | Loadable::Loading => {
            return quiet_message(ui, "\u{2026}".into());
        }
    };
    now.position_ms = lyrics_clock(ui, &now);
    let style = super::spotify_lyrics::Style {
        size: CARD_LINE_SIZE,
        gap: CARD_LINE_GAP,
        anchor: 0.0,
        margin: 0.0,
        fade_into: None,
        interactive: false,
    };
    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body));
    show_lines(
        app,
        &mut body_ui,
        "spotify-lyrics-card",
        &lyrics,
        &now,
        true,
        &style,
    );
    // The lines to come fade into the card at its foot.
    let foot = Rect::from_min_max(
        pos2(rect.left(), body.bottom() - 36.0),
        pos2(rect.right(), body.bottom()),
    );
    ui.painter()
        .add(widgets::vertical_gradient(foot, Color32::TRANSPARENT, fill));
    wake_for_next_change(ui, &lyrics, &now);
}

fn contents(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let Some(mut now) = app.now_playing() else {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Mic,
            &gettext(app.locale, "Nothing playing"),
            &gettext(app.locale, "Play a song to see its lyrics."),
        );
        return;
    };
    let lyrics = match &app.lyrics {
        Loadable::NotLoaded | Loadable::Loading => {
            if !app.network_reachable {
                widgets::empty_state(
                    ui,
                    &palette,
                    Icon::WifiOff,
                    &gettext(app.locale, "You're offline"),
                    &gettext(
                        app.locale,
                        "Spotifast will reconnect automatically when your connection returns.",
                    ),
                );
            } else {
                widgets::loading_row(ui, &palette, app.locale);
            }
            return;
        }
        Loadable::Failed(error) => {
            if !app.network_reachable {
                widgets::empty_state(
                    ui,
                    &palette,
                    Icon::WifiOff,
                    &gettext(app.locale, "You're offline"),
                    &gettext(
                        app.locale,
                        "Spotifast will reconnect automatically when your connection returns.",
                    ),
                );
                return;
            }
            let message = gettext(
                app.locale,
                // Translators: Keep {error} unchanged. It is the original failure detail.
                "Couldn't fetch the lyrics: {error}",
            )
            .replace("{error}", error);
            ui.add_space(8.0);
            theme::text(ui, message, theme::regular(13.0), palette.secondary);
            ui.add_space(8.0);
            if theme::pill_button(ui, &palette, &gettext(app.locale, "Try again"), false).clicked()
            {
                app.request_lyrics();
            }
            return;
        }
        Loadable::Loaded(None) => {
            widgets::empty_state(
                ui,
                &palette,
                Icon::Mic,
                &gettext(app.locale, "No lyrics"),
                &gettext(app.locale, "No lyrics found for this track."),
            );
            super::own_lyrics::offer_upload(app, ui, &palette);
            return;
        }
        Loadable::Loaded(Some(lyrics)) if lyrics.instrumental => {
            widgets::empty_state(
                ui,
                &palette,
                Icon::Music,
                &gettext(app.locale, "Instrumental"),
                &gettext(app.locale, "No timed lyrics for this track."),
            );
            return;
        }
        Loadable::Loaded(Some(lyrics)) => app.lyrics_as_timed(lyrics),
    };
    now.position_ms = lyrics_clock(ui, &now);

    let style = super::spotify_lyrics::Style {
        size: LINE_SIZE,
        gap: LINE_GAP,
        anchor: SUNG_LINE_AT,
        margin: 4.0,
        fade_into: None,
        interactive: true,
    };
    let view = ui.available_rect_before_wrap();
    let shown = show_lines(
        app,
        ui,
        "spotify-lyrics-panel",
        &lyrics,
        &now,
        app.lyrics_following,
        &style,
    );
    paint_edge_fades(ui, view);
    if lyrics.has_words() || app.settings.lyrics_style == LyricsStyle::Apple {
        wake_for_next_change(ui, &lyrics, &now);
    }
    if let Some(at_ms) = shown.seek {
        app.actions.push(Action::Seek(at_ms));
        app.lyrics_following = true;
    } else if shown.scrolled_by_hand {
        // Scrolling by hand means the reader wants to look elsewhere; the
        // Follow button in the header picks the song back up.
        app.lyrics_following = false;
    }
    app.lyrics_line_shown = Some(shown.active_line);
}

pub fn fullscreen(app: &mut App, ui: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::Palette::dark().window))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            background(app, ui, rect);
            // The empty space is the backdrop's switch, as the player bar's
            // is its visualizer's. Everything drawn after this takes its own
            // clicks, and a drag is no click.
            #[cfg(feature = "milkdrop")]
            if ui
                .interact(rect, ui.scope_id().with("lyrics-backdrop"), Sense::click())
                .clicked()
            {
                app.actions.push(Action::ToggleLyricsMilkdrop);
            }
            // The window's own buttons sit in the top right corner when
            // Spotifast draws its title bar: the header starts below them.
            let controls = fastframe_titlebar::footprint(ui.ctx(), theme::CUSTOM_TOP_BAR_HEIGHT);
            let top = theme::titlebar_inset(ui.ctx())
                + if controls.right > 0.0 {
                    controls.height + 12.0
                } else {
                    24.0
                };
            if app.now_playing().is_some() && rect.width() >= COVER_BESIDE_MIN_WIDTH {
                with_cover(app, ui, rect, top);
                return;
            }
            let width = fullscreen_content_width(rect.width());
            let region = Rect::from_min_max(
                pos2(rect.center().x - width / 2.0, rect.top() + top),
                pos2(rect.center().x + width / 2.0, rect.bottom()),
            );
            let mut content = ui.new_child(UiBuilder::new().max_rect(region));
            fullscreen_header(app, &mut content);
            content.add_space(20.0);
            track_heading(app, &mut content);
            content.add_space(16.0);
            fullscreen_contents(app, &mut content);
        });
}

/// The widest the lyrics get beside the cover, so lines stay easy to read.
const LYRICS_BESIDE_WIDTH: f32 = 640.0;

/// The narrowest window that shows the cover beside the lyrics; narrower
/// ones keep a single column with a small cover in the heading.
const COVER_BESIDE_MIN_WIDTH: f32 = 900.0;

/// Full screen with the cover large: beside the lyrics when there are
/// words to follow, and alone in the middle when there are none, a calm
/// view of what is playing.
fn with_cover(app: &mut App, ui: &mut egui::Ui, rect: Rect, top: f32) {
    let outer = Rect::from_min_max(
        pos2(rect.left() + 48.0, rect.top() + top),
        pos2(rect.right() - 48.0, rect.bottom() - 40.0),
    );
    let mut header = ui.new_child(UiBuilder::new().max_rect(outer));
    fullscreen_header(app, &mut header);
    let below = Rect::from_min_max(
        pos2(outer.left(), header.min_rect().bottom() + 24.0),
        outer.max,
    );
    // The cover moves aside only for words to read. While they load it
    // stays in the middle, so a song that turns out to have none never
    // moves at all.
    let words = matches!(&app.lyrics, Loadable::Loaded(Some(lyrics)) if !lyrics.instrumental);
    // The queue docks right while its flag is on, in both arrangements.
    // Without it the room below is untouched, preserving the stock layout.
    let gap = 64.0;
    let queue_width = if app.show_queue_panel {
        // Shared with the side panel's persisted width; the column's drag
        // strip below writes the same field.
        app.settings.queue_width.clamp(
            super::queue::FULLSCREEN_COLUMN_MIN,
            super::queue::FULLSCREEN_COLUMN_MAX,
        )
    } else {
        0.0
    };
    let queue_gap = if app.show_queue_panel { gap } else { 0.0 };
    let lyrics_end = below.right() - queue_width - queue_gap;
    if app.show_queue_panel {
        let queue_rect = Rect::from_min_max(
            pos2(below.right() - queue_width, below.top()),
            pos2(below.right(), below.bottom()),
        );
        let mut queue_ui = ui.new_child(UiBuilder::new().max_rect(queue_rect));
        super::queue::fullscreen_column(app, &mut queue_ui);
    }
    if words {
        if app.show_queue_panel {
            // The cover docks left; the lyrics take the middle that remains.
            let room = lyrics_end - below.left();
            let side = (room * 0.42).min(below.height() - 90.0).clamp(160.0, 520.0);
            let column = Rect::from_min_size(
                pos2(below.left(), below.center().y - (side + 90.0) / 2.0),
                vec2(side, side + 90.0),
            );
            big_cover(app, ui, column, Align::Min);
            let lyrics_avail = lyrics_end - column.right() - gap;
            let lyrics_width = lyrics_avail.clamp(80.0, LYRICS_BESIDE_WIDTH);
            // Centre the block between the cover and the queue when there is
            // room to spare; it hugs the cover on narrow windows.
            let lyrics_x = column.right() + gap + (lyrics_avail - lyrics_width).max(0.0) / 2.0;
            let lyrics = Rect::from_min_max(
                pos2(lyrics_x, below.top()),
                pos2(lyrics_x + lyrics_width, below.bottom()),
            );
            let mut content = ui.new_child(UiBuilder::new().max_rect(lyrics));
            fullscreen_contents(app, &mut content);
        } else {
            // The cover and the lyrics are one group, centred in the window.
            let side = (below.width() * 0.38)
                .min(below.height() - 90.0)
                .clamp(200.0, 520.0);
            let lyrics_width = (below.width() - side - gap).min(LYRICS_BESIDE_WIDTH);
            let left = below.center().x - (side + gap + lyrics_width) / 2.0;
            let column = Rect::from_min_size(
                pos2(left, below.center().y - (side + 90.0) / 2.0),
                vec2(side, side + 90.0),
            );
            big_cover(app, ui, column, Align::Min);
            let lyrics = Rect::from_min_max(
                pos2(column.right() + gap, below.top()),
                pos2(column.right() + gap + lyrics_width, below.bottom()),
            );
            let mut content = ui.new_child(UiBuilder::new().max_rect(lyrics));
            fullscreen_contents(app, &mut content);
        }
    } else {
        let span = Rect::from_min_max(
            pos2(below.left(), below.top()),
            pos2(lyrics_end, below.bottom()),
        );
        // Without the queue the span is the whole room, matching the stock
        // centred cover exactly.
        let min_side = if app.show_queue_panel { 160.0 } else { 200.0 };
        let side = (span.height() - 140.0)
            .min(span.width() * 0.5)
            .clamp(min_side, 560.0);
        let column = Rect::from_center_size(span.center(), vec2(side, side + 90.0));
        big_cover(app, ui, column, Align::Center);
        // Why there are no words, quietly, under the song, or that they
        // are still being fetched.
        let (heading, detail) = match &app.lyrics {
            Loadable::Loaded(Some(_)) => (
                gettext(app.locale, "Instrumental"),
                gettext(app.locale, "No timed lyrics for this track."),
            ),
            Loadable::Loaded(None) => (
                gettext(app.locale, "No lyrics"),
                gettext(app.locale, "No lyrics found for this track."),
            ),
            Loadable::Failed(error) => (
                gettext(
                    app.locale,
                    // Translators: Keep {error} unchanged. It is the original failure detail.
                    "Couldn't fetch the lyrics: {error}",
                )
                .replace("{error}", error)
                .into(),
                Default::default(),
            ),
            Loadable::NotLoaded | Loadable::Loading => {
                (gettext(app.locale, "Loading…"), Default::default())
            }
        };
        let heading = ui.painter().text(
            pos2(column.center().x, column.bottom() + 8.0),
            egui::Align2::CENTER_TOP,
            heading,
            theme::semibold(13.0),
            Color32::from_gray(200),
        );
        if matches!(app.lyrics, Loadable::Failed(_)) {
            let retry = Rect::from_center_size(
                pos2(column.center().x, heading.bottom() + 24.0),
                vec2(column.width(), 32.0),
            );
            let mut retry_ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(retry)
                    .layout(Layout::top_down(Align::Center)),
            );
            let label = gettext(app.locale, "Try again");
            if theme::pill_button(&mut retry_ui, &theme::Palette::dark(), &label, false).clicked() {
                app.actions.push(Action::RetryLyrics);
            }
            return;
        }
        ui.painter().text(
            pos2(column.center().x, heading.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            detail,
            theme::regular(13.0),
            Color32::from_gray(170),
        );
    }
}

/// The playing song's cover filling the top of `column`, with its title and
/// artists beneath, aligned to its left edge or centred.
fn big_cover(app: &mut App, ui: &mut egui::Ui, column: Rect, align: Align) {
    let Some(now) = app.now_playing() else {
        return;
    };
    let side = column.width();
    let cover = Rect::from_min_size(column.min, vec2(side, side));
    let radius = 10.0;
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 18],
            blur: 48,
            spread: 0,
            color: Color32::from_black_alpha(140),
        }
        .as_shape(cover, radius),
    );
    widgets::playing_cover(
        ui,
        &theme::Palette::dark(),
        app.backend.art(),
        "fullscreen-lyrics",
        now.art_url.as_deref().or(now.art_small.as_deref()),
        cover,
        radius,
    );
    let art = now.art_url.is_some() || now.art_small.is_some();
    cover_opens_immersive(app, ui, cover, art);
    let words = Rect::from_min_max(pos2(column.left(), cover.bottom() + 18.0), column.max);
    let mut text = ui.new_child(
        UiBuilder::new()
            .max_rect(words)
            .layout(Layout::top_down(align)),
    );
    text.spacing_mut().item_spacing.y = 4.0;
    text.add(
        egui::Label::new(
            egui::RichText::new(&now.title)
                .font(theme::semibold(22.0))
                .color(Color32::WHITE),
        )
        .truncate(),
    );
    text.add(
        egui::Label::new(
            egui::RichText::new(&now.subtitle)
                .font(theme::regular(14.0))
                .color(Color32::from_gray(225)),
        )
        .truncate(),
    );
}

fn fullscreen_content_width(viewport_width: f32) -> f32 {
    let available = (viewport_width - 48.0).max(0.0);
    (viewport_width * 0.72).clamp(400.0, 960.0).min(available)
}

/// How bright the brightest of the picture may stay behind the words, so a
/// white preset reads like the dimmed art does.
const BACKDROP_GLOW: f32 = 0.2;
/// The dimming's limits: even a dark preset's sparks stay this far under the
/// white of the words, and a bright one is never lost altogether.
const BACKDROP_DIM: std::ops::RangeInclusive<f32> = 0.2..=0.32;

/// How much of the picture's brightness to keep, for one this bright.
fn backdrop_dim(glow: f32) -> f32 {
    (BACKDROP_GLOW / glow.max(0.01)).clamp(*BACKDROP_DIM.start(), *BACKDROP_DIM.end())
}

/// MilkDrop filling `rect`, dimmed so the words stay clear whatever it draws.
/// `false` leaves the art: there is no picture yet, or none to be had.
#[cfg(feature = "milkdrop")]
fn milkdrop_backdrop(app: &mut App, ui: &mut egui::Ui, rect: Rect) -> bool {
    use crate::milkdrop::pane::{Picture, UV};
    if !app.milkdrop_behind_lyrics() {
        return false;
    }
    let ctx = ui.ctx().clone();
    let pixels = rect.size() * ctx.pixels_per_point();
    let picture = app.milkdrop_picture(&ctx, [pixels.x, pixels.y]);
    let Picture::Frame(texture) = picture else {
        if picture == Picture::Waiting {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            // No MilkDrop to be had: as if the art was never clicked.
            app.actions.push(Action::LeaveImmersive);
        }
        return false;
    };
    app.immersive_arrived();
    let dim = ctx.animate_value_with_time(
        egui::Id::unique("lyrics-backdrop-dim"),
        backdrop_dim(app.milkdrop_glow()),
        crate::motion::seconds(&ctx, 0.5),
    );
    let tint = Color32::from_gray((dim * 255.0).round() as u8);
    ui.painter()
        .with_clip_rect(rect)
        .image(texture, rect, UV, tint);
    if app.now_playing().is_some_and(|now| now.playing) {
        theme::visualiser_frame(&ctx, Some(app.milkdrop_pane_fps()));
    }
    true
}

/// MilkDrop alone, edge to edge and at full brightness, under the root of the
/// window so that the player bar comes and goes over it without resizing it.
/// Returns whether the controls show.
#[cfg(feature = "milkdrop")]
pub fn immersive(app: &mut App, ui: &mut egui::Ui) -> bool {
    use crate::milkdrop::pane::{Picture, UV};
    let ctx = ui.ctx().clone();
    let rect = ctx.viewport_rect();
    ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
    let pixels = rect.size() * ctx.pixels_per_point();
    match app.milkdrop_picture(&ctx, [pixels.x, pixels.y]) {
        Picture::Frame(texture) => {
            ui.painter().image(texture, rect, UV, Color32::WHITE);
        }
        Picture::Waiting => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
        Picture::None => app.actions.push(Action::LeaveImmersive),
    }
    if app.now_playing().is_some_and(|now| now.playing) {
        theme::visualiser_frame(&ctx, Some(app.milkdrop_pane_fps()));
    }
    let moved = ctx.input(|input| input.pointer.delta() != egui::Vec2::ZERO);
    let now = ctx.input(|input| input.time);
    let left = app.immersive_controls(moved, now);
    match left {
        Some(left) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(left)),
        None => ctx.set_cursor_icon(egui::CursorIcon::None),
    }
    left.is_some()
}

/// Everything in immersive mode that is not a control: any click there brings
/// the view back.
#[cfg(feature = "milkdrop")]
pub fn immersive_click(app: &mut App, ui: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(Frame::new())
        .show(ui, |ui| {
            let rect = ui.max_rect();
            if ui
                .interact(rect, ui.scope_id().with("immersive"), Sense::click())
                .clicked()
            {
                app.actions.push(Action::LeaveImmersive);
            }
        });
}

/// The cover is the way into immersive mode, if there is MilkDrop to go to.
fn cover_opens_immersive(app: &mut App, ui: &egui::Ui, cover: Rect, art: bool) {
    #[cfg(feature = "milkdrop")]
    if art
        && ui
            .interact(cover, ui.scope_id().with("lyrics-cover"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    {
        app.actions.push(Action::EnterImmersive);
    }
    #[cfg(not(feature = "milkdrop"))]
    let _ = (app, ui, cover, art);
}

fn background(app: &mut App, ui: &mut egui::Ui, rect: Rect) {
    theme::apply_local(ui, &theme::Palette::dark());
    #[cfg(feature = "milkdrop")]
    if milkdrop_backdrop(app, ui, rect) {
        return;
    }
    let color = spotify_backdrop(app, ui.ctx());
    ui.painter()
        .with_clip_rect(rect)
        .rect_filled(rect, 0.0, color);
}

fn fullscreen_header(app: &mut App, ui: &mut egui::Ui) {
    let palette = theme::Palette::dark();
    ui.horizontal(|ui| {
        theme::text(
            ui,
            gettext(app.locale, "Lyrics"),
            theme::bold(18.0),
            palette.text,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::Shrink,
                18.0,
                palette.text,
                palette.text,
                &gettext(app.locale, "Leave full screen (Esc)"),
            )
            .clicked()
            {
                app.actions.push(Action::SetLyricsFullscreen(false));
            }
            if app.lyrics_in_window
                && theme::icon_button(
                    ui,
                    Icon::Monitor,
                    18.0,
                    palette.text,
                    palette.text,
                    &gettext(app.locale, "Full screen"),
                )
                .clicked()
            {
                app.actions.push(Action::LyricsToScreen);
            }
            super::own_lyrics::button(app, ui, 18.0, palette.text, palette.text);
            let loaded = matches!(&app.lyrics, Loadable::Loaded(Some(_)));
            if loaded
                && !app.lyrics_following
                && theme::pill_button(
                    ui,
                    &palette,
                    &pgettext(app.locale, "lyrics", "Follow"),
                    false,
                )
                .clicked()
            {
                app.actions.push(Action::FollowLyrics);
            }
        });
    });
}

fn track_heading(app: &mut App, ui: &mut egui::Ui) {
    if let Some(now) = app.now_playing() {
        ui.horizontal(|ui| {
            let size = 52.0;
            let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
            widgets::playing_cover(
                ui,
                &theme::Palette::dark(),
                app.backend.art(),
                "lyrics-heading",
                app.small_art(&now, size),
                rect,
                4.0,
            );
            let art = now.art_url.is_some() || now.art_small.is_some();
            cover_opens_immersive(app, ui, rect, art);
            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&now.title)
                            .font(theme::semibold(22.0))
                            .color(Color32::WHITE),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&now.subtitle)
                            .font(theme::regular(13.0))
                            .color(Color32::from_gray(235)),
                    )
                    .truncate(),
                );
            });
        });
    }
}

fn fullscreen_contents(app: &mut App, ui: &mut egui::Ui) {
    let palette = theme::Palette::dark();
    let Some(mut now) = app.now_playing() else {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Mic,
            &gettext(app.locale, "Nothing playing"),
            &gettext(app.locale, "Play a song to see its lyrics."),
        );
        return;
    };
    let lyrics = match &app.lyrics {
        Loadable::NotLoaded | Loadable::Loading => {
            widgets::loading_row(ui, &palette, app.locale);
            return;
        }
        Loadable::Failed(error) => {
            let message = gettext(
                app.locale,
                // Translators: Keep {error} unchanged. It is the original failure detail.
                "Couldn't fetch the lyrics: {error}",
            )
            .replace("{error}", error);
            ui.add_space(8.0);
            theme::text(ui, message, theme::regular(13.0), palette.text);
            ui.add_space(8.0);
            if theme::pill_button(ui, &palette, &gettext(app.locale, "Try again"), false).clicked()
            {
                app.actions.push(Action::RetryLyrics);
            }
            return;
        }
        Loadable::Loaded(None) => {
            widgets::empty_state(
                ui,
                &palette,
                Icon::Mic,
                &gettext(app.locale, "No lyrics"),
                &gettext(app.locale, "No lyrics found for this track."),
            );
            super::own_lyrics::offer_upload(app, ui, &palette);
            return;
        }
        Loadable::Loaded(Some(lyrics)) if lyrics.instrumental => {
            widgets::empty_state(
                ui,
                &palette,
                Icon::Music,
                &gettext(app.locale, "Instrumental"),
                &gettext(app.locale, "No timed lyrics for this track."),
            );
            return;
        }
        Loadable::Loaded(Some(lyrics)) => app.lyrics_as_timed(lyrics),
    };
    now.position_ms = lyrics_clock(ui, &now);

    let active = lyrics.active_line(now.position_ms);
    // A Follow click resets the remembered line after drawing. Other frames
    // record the shown line before any line-click action restores following.
    if !app
        .actions
        .iter()
        .any(|action| matches!(action, Action::FollowLyrics))
    {
        app.actions.push(Action::LyricsLineShown(active));
    }
    let size = (ui.available_width() * 0.046).clamp(28.0, 42.0);
    let backdrop = spotify_backdrop(app, ui.ctx());
    let style = super::spotify_lyrics::Style {
        size,
        gap: FULLSCREEN_LINE_GAP,
        anchor: SUNG_LINE_AT,
        margin: 0.0,
        fade_into: Some(backdrop),
        interactive: true,
    };
    let shown = show_lines(
        app,
        ui,
        "spotify-lyrics-fullscreen",
        &lyrics,
        &now,
        app.lyrics_following,
        &style,
    );
    if let Some(at_ms) = shown.seek {
        app.actions.push(Action::Seek(at_ms));
        app.actions.push(Action::FollowLyrics);
    } else if shown.scrolled_by_hand && app.lyrics_following {
        // Scrolling by hand means the reader wants to look elsewhere; the
        // Follow button in the header picks the song back up.
        app.actions.push(Action::PauseLyricsFollow);
    }
    wake_for_next_change(ui, &lyrics, &now);
}

#[cfg(test)]
mod tests {
    use super::fullscreen_content_width;

    #[test]
    fn fullscreen_content_width_never_inverts_a_narrow_viewport() {
        for viewport_width in [0.0, 24.0, 47.0, 48.0, 64.0, 760.0, 2_000.0] {
            let width = fullscreen_content_width(viewport_width);
            assert!(width >= 0.0);
            assert!(width <= (viewport_width - 48.0).max(0.0));
        }
        assert_eq!(fullscreen_content_width(47.0), 0.0);
        assert_eq!(fullscreen_content_width(2_000.0), 960.0);
    }

    /// A white picture ends up as dark as the dimmed art, and full white
    /// words on it above WCAG's 7:1.
    #[test]
    fn white_is_dimmed_until_the_words_read_on_it() {
        let dim = super::backdrop_dim(1.0);
        let linear = |value: f32| ((value + 0.055) / 1.055).powf(2.4);
        let contrast = 1.05 / (linear(dim) + 0.05);
        assert!(contrast >= 7.0, "{contrast}");
    }

    #[test]
    fn a_dark_picture_is_dimmed_less_but_never_left_alone() {
        assert!(super::backdrop_dim(0.1) > super::backdrop_dim(1.0));
        assert!(super::backdrop_dim(0.0) <= 0.32);
    }
}
