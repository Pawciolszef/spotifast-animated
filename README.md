# Spotifast Animated

**An unofficial, vibe-coded fork of [Spotifast](https://github.com/crmne/spotifast)
that adds animations, a Spotify-style lyrics view and a few extra features.**

Spotifast is a native Spotify client written in Rust with egui, made by
[Carmine Paolino](https://github.com/crmne). It plays music through Spotify
Soloist or the built-in librespot player and has no browser engine. This
fork keeps all of that and layers more motion and colour on top.

> [!WARNING]
> **This fork is vibe-coded.** Almost all of its changes were written by an
> AI (Claude Code) from casual prompts, then tried out in the app rather than
> reviewed line by line. Expect rough edges. It is not endorsed by or
> affiliated with the Spotifast project or with Spotify, so please don't
> report this fork's bugs upstream.

## What this fork adds

### Lyrics that look like Spotify's

- One solid backdrop in the colour of the album cover, large bold lines,
  sung and past lines in white and the lines to come darker, like Spotify's
  own apps.
- The view glides to the line being sung. Click a line to jump there in the
  song; scroll or drag to read ahead, and it stops following until you're
  done.
- Full screen lyrics fill the app's window instead of the whole screen, and
  middle-click autoscroll works in them.

### Word-by-word lyrics, only when they're real

- Words light up one by one when a source actually times them: the
  community [AMLL TTML database](https://github.com/amll-dev/amll-ttml-db)
  (looked up by Spotify track ID), Enhanced LRC from
  [LRCLIB](https://lrclib.net), or a `.ttml` / `.lrc` file next to a local
  song.
- Lyrics timed only by the line light up a whole line at a time. The fork
  never guesses word timings, so no fake sweep runs ahead of the singer.

### Two lyrics animations to pick from

- **Spotify style**, the default, is the look described above. **Apple Music
  style** fills, lifts and glows the words as they're sung and blurs the
  other lines.
- Switch between them with the gear in any lyrics view, or in Settings →
  Lyrics. The choice covers the lyrics panel, full screen and the Now
  playing card, for word-timed and line-timed lyrics alike.

### Line by line or word by word

- When a song has both timings, the same gear lets you choose: **Automatic**,
  **Line by line** or **Word by word**. The choice applies to every song and
  is in Settings → Lyrics too.
- Automatic keeps to your own file if you've added one, and otherwise prefers
  word by word. If your file only times the lines, Word by word shows another
  source's word-timed lyrics when there are any.

### Your own TTML lyrics

- Missing or wrong lyrics? Play the song, click the gear in the lyrics view
  and pick **Upload TTML…**. Your file then comes before every other source
  for that song, including the same recording on another album.
- **Your TTML lyrics** lists every song you've added a file for. Play it,
  save a copy of the file, or delete it there.
- The files stay on your computer. Nothing is uploaded anywhere.

### The album's colour across the whole app

- With **Colour from album art** on (Settings → Appearance), the window,
  sidebar, panels, cards and player bar take on the playing cover's colour.
  Dark themes stay dark, light themes get a pastel shade.
- It works over any theme: the built-in ones, your own theme files, or
  Omarchy's. Only backgrounds change; text and the accent keep the theme's
  colours, so everything stays readable.
- The colour eases from one song to the next instead of jumping.

### An interactive Now playing panel

- The cover lifts and dims under the pointer and shows previous, play/pause
  and next buttons.
- The title links to the album and scrolls like a marquee when it's too long
  to fit. Each artist links to their own page.
- Liking a song sets off a small burst around the heart.
- The title and artists slide in when the song changes.
- Drag the cover, title or an artist onto a playlist to add the song.
  Right-click any of them for the song's menu.

### And more

- Side panels slide in and out, and the sidebar collapses to a column of
  covers when you drag it narrow.
- [stats.fm](https://stats.fm): a card showing how many times you've played
  the current song, and a window with your profile's statistics.
- Spotify DJ: between songs it shows **DJ is speaking…** instead of jumping
  straight to the next track. This one is experimental.
- The lyrics features are translated into every language Spotifast supports.
  The stats.fm window and parts of the Now playing panel are still in
  English only.
- Animations respect your system's reduced-motion setting.

## Download

Windows x64 builds are on the [Releases](../../releases) page: unzip and run
`Spotifast.exe`. They're built by GitHub Actions from this repository's tags
and aren't code-signed, so Windows SmartScreen may warn you the first time.

Setup and requirements are the same as
[upstream Spotifast](https://github.com/crmne/spotifast#start-listening).

## Building

```sh
# Pinned toolchain from rust-toolchain.toml
cargo build --release
# Without MilkDrop, which needs cmake, a C++ compiler and libclang:
cargo build --release --no-default-features --features soloist-native-audio
```

The binary ends up in `target/release/`. To look around without a Spotify
account:

```sh
cargo run --features demo -- --demo
```

**Spotify Premium is required for playback**, just as it is upstream.

> [!NOTE]
> This fork doesn't update itself. The built-in updater would find upstream
> Spotifast's releases and replace the fork with them, so it is switched off
> and its settings are hidden. To update, pull this repository and build
> again.

## Documentation

`docs/` is upstream's documentation and covers everything this fork leaves
alone. Read it at [spotifast.rocks](https://spotifast.rocks).

## Credits and license

- [Spotifast](https://github.com/crmne/spotifast) by Carmine Paolino and its
  contributors. This fork would be nothing without it.
- Lyrics from the [AMLL TTML database](https://github.com/amll-dev/amll-ttml-db)
  and [LRCLIB](https://lrclib.net).
- Uses [librespot](https://github.com/librespot-org/librespot),
  [egui](https://www.egui.rs), [fastframe](https://fastframe.dev),
  the [Inter](https://rsms.me/inter/) typeface (OFL) and
  [Lucide](https://lucide.dev) icons (ISC).

MIT licensed, like upstream; see [LICENSE](LICENSE).

Spotify is a trademark of Spotify AB. This project is not affiliated with
Spotify.
