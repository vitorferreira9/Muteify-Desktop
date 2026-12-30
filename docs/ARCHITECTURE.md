# Muteify Desktop architecture

Muteify Desktop is a local-first Windows app. It has no backend, no account and no remote
database. It shares its ideas, data model and share codes with
[Muteify for Android](https://github.com/vitorferreira9/Muteify), but no code or files: each
project builds on its own.

## Stack

| Item | Why |
| --- | --- |
| Rust 2021, one crate | One program, no runtime to install |
| Dioxus 0.7 (desktop) | UI in Rust, drawn by the WebView2 that Windows 11 ships with |
| tokio | Network, files and background work, on a runtime of the app's own |
| rusqlite (bundled SQLite) | The library |
| reqwest with the Windows TLS stack | Every request |
| axum | The local server the window reads from |
| iroh | Jams: direct connections between computers |
| souvlaki | Windows' media controls |
| cargo-packager with the WiX Toolset | The installer, an MSI |

The player has to be YouTube's official IFrame player, which needs a web view, so the whole
window is one.

## Layout

```
src/
├── main.rs          log, single instance, WebView2 check, window
├── app.rs           App: every service, built once at start
├── instance.rs      one running app; hands links over to it
├── server.rs        local web server: player page, offline audio, covers
├── model.rs         models used by the data and the UI
├── startup.rs       starting with Windows
├── tray.rs          the icon next to the clock, its menu and notice
├── shortcuts.rs     the player's shortcuts: their actions, first keys and the user's
├── overlay.rs       the window of the overlay for games, and its shortcut
├── ai/              the assistant: providers, their two APIs, its tools and the chat
├── jam/             jams: the connections, the messages, following the host
├── core/            no knowledge of any screen or service
│   ├── db.rs        SQLite connection and change notifications; schema.sql
│   ├── http.rs      the shared HTTP client
│   ├── prefs.rs     settings, one JSON file
│   ├── rt.rs        the tokio runtime
│   ├── strings.rs   texts in both languages
│   └── text.rs      normalized keys, durations, sizes
├── data/
│   ├── links.rs     links the app imports from, and reading them
│   ├── youtube.rs   the only YouTube Music code: web client and parsers
│   ├── library.rs   every read and write of the library
│   ├── matching.rs  finds each track on YouTube Music
│   ├── sync.rs      reads a saved playlist from its source again
│   ├── radio.rs     mixes, autoplay, similar songs, other versions
│   ├── explore.rs   charts, genres and their covers
│   ├── lyrics.rs    LRCLIB client, LRC parser
│   ├── share.rs     playlists as codes and QR codes
│   ├── covers.rs    covers kept on disk
│   ├── downloads.rs offline playlists
│   └── updater.rs   self-update from GitHub releases
├── player/
│   ├── queue.rs     the queue's rules, as plain values
│   ├── controller.rs  state machine of what plays
│   ├── media.rs     media keys and Windows' media controls
│   └── outputs.rs   audio outputs
├── voice/
│   ├── mic.rs       records one request, up to the silence after it
│   ├── notice.rs    the notice over every program
│   ├── song.rs      which of the songs found was asked for
│   └── whisper.rs   its models, and speech into text on this computer
└── ui/              screens, menus and the player bar
assets/              style sheet, page scripts, texts, font and logo
installer/           MSI template, its texts, images and the icon
```

There is no dependency injection library: `App` (`app.rs`) is built by hand and read with
`app()`.

## The window

`ui::Shell` is a grid: top bar, library, page, side panel and player bar.

- `ui/state.rs` holds `Nav`, the history of open pages. Back and forward move through it, and
  a page keeps its state and scroll position while it is in the history (the last 20).
- `ui/kit.rs` has the shared pieces: rows, cards, menus, dialogs and headers. Their styles
  are in `assets/style.css`.
- `assets/app.js` handles what single events cannot describe, such as dragging rows, keyboard
  shortcuts and where a menu opens. Each finished gesture reaches Rust as one message.
- The window's size, the side panel and the collapsed library are saved in the settings. The
  smallest window is 800 × 600.

Texts live in `assets/strings.xml` and `assets/strings-pt.xml`, in Android's format, so a
text can be copied between the two projects as it is. They are compiled into the program.

## Requests by voice

A global shortcut (`Ctrl+Alt+T`) records one sentence, and `ui/voice.rs` plays the song it names.

- Whisper turns the speech into text on this computer. No language model reads it.
- What was said is searched on YouTube Music, whose search forgives misspelled names: once as it
  was said and once without the first word, usually a verb. `song::meant` takes the one whose
  title and artist sound most like the request. There are no phrases in the code, and so no
  commands such as pausing, which have shortcuts of their own.
- The Whisper model is not in the installer. It is downloaded on the first request, from a
  fixed revision, and checked by its SHA-256.
- `.cargo/config.toml` says how whisper.cpp is compiled: optimized, and for any processor with
  AVX2 rather than the one that compiles. The C++ runtime is linked in, so that
  Muteify opens on a Windows without it.
- The music pauses while the microphone is open, and goes on if no song is found.
- The notice is a plain Windows window, not a web view: it opens at once and takes no focus.

## The assistant

A chat in the side panel, answered by a model the user connects: Gemini, OpenAI, Anthropic,
OpenRouter, or one served on the computer by Ollama, LM Studio, llama.cpp and the like.

- `ai/wire.rs` speaks two APIs, streamed: OpenAI's chat completions, which all but Anthropic
  have, and Anthropic's Messages. Replies go back into the conversation as they came.
- `ai/tools.rs` is all the model can do: search, play, control the player, read the library,
  create and edit playlists. It cannot delete a playlist, and a removal of songs can be undone.
- `ai/chat.rs` asks, runs the calls and asks again, at most 12 times for each request.
- Keys are in the Windows Credential Manager. A service's address is fixed, so its key goes
  nowhere else; only local ones can be changed.
- Nothing is sent until the user connects a provider and writes a message.

## The overlay for games

`overlay.rs` and `ui/game.rs` draw the player over a game when a global shortcut is pressed
(`Alt+M` unless the user records another one). It is off until turned on in Settings.

- It is a second, transparent window over the game's whole monitor. Nothing is injected into
  the game, so anti-cheat programs have nothing to object to. The price is that a game in true
  exclusive full screen minimizes when it opens (seen with Valorant); borderless window works,
  and so should a game run with the full-screen optimizations of Windows.
- The window is made when the option is turned on and stays hidden, so that it opens at once.
  Its page is empty while hidden.
- Dioxus shows or hides every window once it loads, as the first one says. The main window is
  therefore created hidden, and `ui::Root` shows it.
- Opening takes the focus, so the game lets go of the mouse; closing gives it back. Over
  exclusive full screen it does not ask for the focus.
- It has its own `VirtualDom`, so signals are not shared with the main window: each one follows
  the services in `App` by itself.

## The local server

`server.rs` listens on a random port of `127.0.0.1`, under a random 128-bit path created at
each start, so other programs and web pages cannot use it. It serves:

- `player.html`, because YouTube's player refuses to run on a page without a web address;
- the audio of offline songs, with byte ranges for seeking;
- covers kept on disk, the font and the logo.

## Jams

Friends hear the same songs at the same time. No sound travels: each app plays the song from
YouTube, and the host sends only what plays and where it is.

- **Connection** (`jam/mod.rs`). Guests connect to the host's computer through iroh, encrypted.
  The project runs no server, but iroh's public relays and DNS, run by n0, help both computers
  find each other and carry the messages when no direct way opens. They are free, limited in
  rate and come with no guarantee. The app contacts them only during a jam.
- **Invite** (`jam/wire.rs`). `MTFJ` and the host's public key, made for that jam alone.
- **Clock** (`jam/follow.rs`). Pings tell how far apart both clocks are; the quickest answer
  wins. The guest then knows where the host is now, however long the message took.
- **Corrections.** Over 700 ms apart the guest jumps; under it, it plays 5 or 10% faster or
  slower until both are within 20 ms.
- What comes from another computer is checked: lengths, video ids, and covers only from
  public https addresses.

## Player

- `controller.rs` holds the queue and the state. It sends `Command`s to `assets/player.js`
  and receives `Event`s from it. Every song has a token, and events of a song that is no
  longer current are ignored.
- `player.js` drives the two things that make sound: the hidden IFrame player, and an
  `<audio>` element for offline songs.
- A track's video is resolved when its turn comes, and the next ones ahead of time. Videos
  that refuse to be embedded (errors 100, 101 and 150) are replaced by the next best match.
- **YouTube identity.** YouTube asks apps that embed its player to say who they are in the
  `Referer` header, and refuses most songs without it. WebView2 sends none from a local page,
  so `identify_to_youtube` (`ui/mod.rs`) adds it to the requests for
  `youtube.com/embed/`.
- **Volume.** The control is a level; the sound's gain is its cube (`loudness` in `prefs.rs`),
  so equal steps sound equal. YouTube only takes whole percents, so `youtube.js`, put in its
  frame, applies the fraction that is missing.
- `queue.rs` has the rules of the queue (insert, reorder, shuffle, Smart Shuffle, repeat) as
  plain values, tested on their own.
- As a guest of a jam the player only does what `jam` says (`follow` and the like); what the
  user asks is refused, except pausing here and adding to the queue.
- The queue is saved, and comes back paused at the same second.

## Importing by link

`links.rs` reduces the pasted text to a Spotify, YouTube or Muteify link and reads what it
points at. Nothing is saved until the user confirms the preview.

- **Spotify:** the JSON in the public page `open.spotify.com/embed/{type}/{id}`. At most 100
  tracks.
- **YouTube and YouTube Music:** the YouTube Music web client (`youtubei/v1`, no key).
  Metadata only, no audio.
- **Muteify:** the playlist is in the code itself. `MTF1` holds the name and the video ids;
  `MTFS` holds the source of an imported playlist. `share.rs` describes the format, which is
  the same on Android.

**Matching** (`matching.rs`) scores YouTube Music search results on title (45%), artist (30%)
and duration (25%). A bad score on any of them vetoes the candidate, and versions nobody
asked for (live, remix, cover) lose points. The result is kept per track.

How the import methods were chosen is recorded in the Android project's
[RESEARCH-IMPORT.md](https://github.com/vitorferreira9/Muteify/blob/main/docs/RESEARCH-IMPORT.md)
(in Portuguese).

## Data

Everything is in `%LOCALAPPDATA%\Muteify\Data`, or in `MUTEIFY_HOME` when it is set:

| Item | Content |
| --- | --- |
| `library.db` | The library: the Android app's tables, plus `track_details` and the columns for order and dates |
| `settings.json` | Settings |
| `covers`, `lyrics` | Caches |
| `playlist-covers` | Images the user chose for playlists; those no playlist shows are deleted at start |
| `downloads` | Offline songs |
| `updates` | A downloaded installer |
| `webview` | WebView2's own data |
| `muteify.log` | Warnings and errors of the last run |

`playlist_tracks` is keyed by `(playlist_id, position)`, which keeps order and duplicates.
Artists and albums are deduplicated by a normalized key: lower case, without accents or
punctuation.

`position` in `playlists` and `playlist_folders` is the place the user gave them in the
library; those without one go first. `custom_order` marks an imported playlist whose songs the
user moved, so that checking its source keeps their order. `added_at` is when a song entered
the playlist in Muteify, since Spotify's public pages do not tell when it was added there.

`details.rs` fills in the album and release date of the songs of an open playlist, in the
background, from Spotify's public track page or a YouTube Music search. Every answer is kept in
`track_details`; a song without a date is tried again later. It also finds the album and artist pages that
open when a name is clicked.

## Offline playlists

`downloads.rs` queues the songs of each playlist kept offline, fetches them in the background
and deletes those no kept playlist holds any more. It asks YouTube for an audio stream with
`find_stream`. YouTube currently refuses these requests on computers (HTTP 403 or a request
to sign in). The project does not bypass that check, so the feature waits for a legitimate
way to work.

## One running app

`instance.rs` uses a named pipe, one per data folder. The first process serves it; a later
one sends its link through the pipe and exits. The installer registers `muteify://`, so
`muteify://p/<code>` opens a shared playlist and `muteify://open/...` opens a page.

## Tray and starting with Windows

Closing the window (its button, Alt+F4 or the taskbar) hides it and `tray.rs` says, with a
notification, that the app is still open. `Quit` in the icon's menu ends it. So does a plain
`WM_CLOSE`, which installers and the Task Manager send: only `SC_CLOSE` comes from the user.
If the tray has no icon of ours, closing ends the app, as nothing could open it again.

`startup.rs` writes the app's entry in the user's `Run` key, with `--autostart`. The registry
is the only record of it, so the setting also shows what the Task Manager turned off. With
"Start minimized" on, a start with that argument leaves the window hidden; opening the app by
hand always shows it. Uninstalling removes the entry, updating does not.

## Installer and updates

`cargo packager --release` reads `[package.metadata.packager]` in `Cargo.toml` and
fills in `installer/main.wxs`. There is one package, with its pages in Portuguese; the app
carries every language itself. cargo-packager's own MSI template installs
for the whole computer, which needs administrator rights and would stop silent updates, so
the project has its own:

- It installs for the current user, in `%LOCALAPPDATA%\Programs\Muteify` or the folder the
  user picks, and creates the shortcuts and the `muteify://` link.
- The `UpgradeCode` must never change: it is how a new version finds and replaces the
  installed one, in any language. An older version does not replace a newer one.
- The app's data is in another folder, so uninstalling keeps it.

`updater.rs` reads `releases/latest` of this repository when the window gets the focus, at
most every 30 minutes. It downloads a newer installer, checks it against the published
SHA-256 and runs it with `msiexec /qn` (silent), plus `REOPEN=1` to have the app open again. That happens when the
user accepts, or when the app quits, never in the middle of a song.

## Visual identity

The same as on Android: AMOLED black `#000000`, lime `#C6F24E` as the only accent, and the
Plus Jakarta Sans typeface. The color of a cover tints the header of its page; behind the
lyrics and the side panel is the cover itself, blurred.
