<div align="center">

<img src="docs/logo.png" alt="Muteify logo" width="120" />

# Muteify Desktop

**Bring your playlists from Spotify and YouTube Music to your PC, and play them in one ad-free library. No account, no server.**

[![CI](https://github.com/vitorferreira9/Muteify-Desktop/actions/workflows/ci.yml/badge.svg)](https://github.com/vitorferreira9/Muteify-Desktop/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/vitorferreira9/Muteify-Desktop?include_prereleases&sort=semver)](https://github.com/vitorferreira9/Muteify-Desktop/releases/latest)
[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-blue.svg)](LICENSE)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4)
![Rust](https://img.shields.io/badge/Rust-Dioxus-CE412B?logo=rust&logoColor=white)

[Download](#download) · [Features](#features) · [Build](#building-from-source) · [Architecture](docs/ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md)

</div>

<p align="center">
  <img src="docs/screenshots/home.png" alt="Home: library on the left, recently played and mixes, the queue on the right and the player bar" width="860" />
</p>
<p align="center">
  <img src="docs/screenshots/playlist.png" alt="Playlist with its header tinted by the cover" width="284" />
  <img src="docs/screenshots/search.png" alt="Search: top result, songs you played and YouTube Music" width="284" />
  <img src="docs/screenshots/artist.png" alt="Artist page with banner, mix and popular songs" width="284" />
</p>

## About

Muteify Desktop is a local-first music player and organizer for Windows, written in Rust.
Paste a link to a Spotify or YouTube Music playlist, album or song, and Muteify copies its
track list into a library that lives on your computer. Each track is matched to its
official recording on YouTube Music and played through YouTube's official embedded player.

There is no sign-up, no backend and no tracking. Your playlists, favorites and history
stay in a local database.

Looking for the phone app? See [Muteify for Android](https://github.com/vitorferreira9/Muteify).
The two are separate projects with separate libraries; playlists go from one to the other
with a share code.

> [!NOTE]
> The interface is in Brazilian Portuguese and English. It follows the language of
> Windows, and you can pick one in Settings.

## Features

**Assistant (optional, with a model you connect)**
- "Assistente" at the top opens a chat: ask it to play a song, pause, queue, build a
  playlist of a style, or organize one of yours. Each step appears with its songs, and a
  removal can be undone.
- Works with Gemini, OpenAI, Anthropic and OpenRouter (your own API key, kept in the Windows
  Credential Manager), or with Ollama, LM Studio or llama.cpp on your computer.
- Nothing is sent until you connect a provider and write a message.

**Made for a computer**
- Your library on the left, the page in the middle, what is playing or the queue on the
  right, and the player along the bottom. Both sides can be collapsed.
- Right-click a song (the one playing too), playlist or folder for its menu, double-click a song to play it, and
  drag songs to reorder them.
- [Keyboard shortcuts](#keyboard-shortcuts), mouse back and forward buttons, and the media
  keys.
- Closing the window keeps the music playing, from the tray next to the clock; quit from the
  icon's menu. In Settings, Muteify can start with Windows, minimized if you like.
- An overlay for games: a shortcut (`Alt+M`, or your own) opens the player, the queue, your
  playlists and the search over the game, without minimizing it. Turn it on in Settings.
- Ask for a song out loud from any program (`Ctrl+Alt+T`): "toca Saturno do BIN". There is no
  account or key: [Whisper](https://github.com/ggml-org/whisper.cpp) turns your voice into text on
  your computer, and only the text is searched on YouTube Music. Its model (190 MB) is downloaded on
  first use, and Settings has others.
- Opening Muteify again, or a `muteify://` link, brings the running window to the front.

**Import by link, no login or API key**
- Spotify playlists, albums and tracks, with per-track covers.
- YouTube and YouTube Music playlists, albums and videos.
- A preview before saving shows the cover, owner, track list and any warning about a
  partial list, and lets you rename the playlist.
- Copied a Spotify, YouTube or Muteify link elsewhere? Muteify offers to import it when you
  come back to its window.

**Share playlists with other Muteify users, no server**
- Muteify shows a QR code and a code to copy. The songs travel inside the code itself.
- It works between computers and phones: scan the QR code with Muteify for Android, or
  paste a code from the phone into Import.
- An imported playlist you did not change shares a short code of its Spotify or YouTube
  source, so the other copy keeps syncing.

**Jams: listen together**
- Start a jam with a playlist and send the invite; up to 16 people hear the same songs at the
  same time, each on their own computer. Guests can add songs to the queue.
- Computers connect straight to each other, encrypted, so guests can see the host's IP address.
  Public relays of [iroh](https://www.iroh.computer) help them connect, only during a jam.

**Library**
- Playlists keep their source order and duplicates; albums and liked songs are collected
  as you import and play.
- Pin playlists and folders to the top, and group playlists in folders.
- Imported playlists check their source when you open them (at most every 15 minutes) and
  wait for you to update. Songs you added keep their places.
- Drag playlists, folders and songs into the order you want, or sort a playlist by title,
  artist, album, date added, release date or duration.
- Click a song to open its album, and an artist to open their page.
- Create your own playlists, with a 2×2 mosaic cover of their songs.
- Give any playlist a cover of your own: click its cover and choose an image.
- Play a playlist or an album straight from its cover in the side library, without opening it.
- A playlist's header takes its cover's color. Search inside it by title, artist or album,
  accents ignored.
- Similar songs suggests what to add at the end of a playlist, and Other versions finds
  live, acoustic, remix and cover versions of a song.

**Discover**
- Home opens with the playlists you played most, the songs you listened to last, one mix
  per artist you play most, and Spotify's charts.
- Explore: YouTube Music's charts and top artists by country, genres and popular podcasts.
- Artist pages, albums and podcasts.
- Explore alternative versions, on the search page, lists what users uploaded: covers, live
  takes and songs that were never released officially.
- Search covers your library and YouTube Music. Type part of a lyric and Muteify finds the
  song.

**Playback**
- Automatic matching scores YouTube Music candidates by title, artist and duration, and
  avoids live, remix and cover versions you did not ask for.
- Shuffle cycles off, shuffle and Smart Shuffle, which mixes in songs like the list's.
- Picks up where you left off: the last queue is back, paused at the second you stopped.
- Autoplay: when the queue is about to end, songs like the one playing are added.
- Synced lyrics in the side panel or over the whole page; click a line to jump there.
  Lyrics come from [LRCLIB](https://lrclib.net).
- Sleep timer, volume, and the audio output in use.
- Windows' media controls show the cover, title and position.

**Design**
- AMOLED black theme with lime highlights, and the Plus Jakarta Sans typeface.

### Keyboard shortcuts

These work over any program, even with Muteify minimized or in the tray. Change them, remove
them or keep them to the app's window in **Settings › Shortcuts**, where you can also give
keys to liking the song, shuffle and repeat.

| Keys | Action |
| --- | --- |
| `Ctrl` + `Alt` + `P` | Play or pause |
| `Ctrl` + `Alt` + `→` / `Ctrl` + `Alt` + `←` | Next or previous song |
| `Ctrl` + `Alt` + `↑` / `Ctrl` + `Alt` + `↓` | Volume up or down |
| `Ctrl` + `Alt` + `M` | Mute |
| `Ctrl` + `Alt` + `T` | Ask for a song by voice |

These work in the app's window:

| Keys | Action |
| --- | --- |
| `Space` | Play or pause |
| `Ctrl` + `→` / `Ctrl` + `←` | Next or previous song |
| `Ctrl` + `K` or `Ctrl` + `F` | Search |
| `Alt` + `←` / `Alt` + `→` | Back or forward |
| `Esc` | Close the menu or dialog, or go back |
| `Enter` | Play the selected song or open the selected item |
| `Ctrl` + click / `Shift` + click | Select several songs; right-click them for their menu |
| `Delete` | Remove the selected songs from the list |
| `Ctrl` + `Z` | Undo the last removal, while its notice is on screen |

## Download

Get the latest Windows Installer package (`.msi`) from the
[**Releases**](https://github.com/vitorferreira9/Muteify-Desktop/releases/latest) page:

`Muteify-<version>-x64.msi` installs the app for the current user, without administrator
rights. The installer's own pages are in Brazilian Portuguese; the app is in English and
Portuguese, and follows Windows until you pick one in Settings. To install from a script, use
`msiexec /i <file> /qn`.

The installer has no code-signing certificate, so Windows SmartScreen may warn about an
unknown publisher. Each release lists a SHA-256 checksum next to the installer; compare it
before you choose **More info** and **Run anyway**:

```powershell
Get-FileHash .\Muteify-<version>-x64.msi
```

Windows 11 already has the WebView2 that Muteify needs. On a Windows 10 without it, Muteify
opens Microsoft's download page.

Uninstalling keeps your library in `%LOCALAPPDATA%\Muteify\Data`. Delete that folder to
remove it too. Downloaded songs are there as well, unless you picked another folder in
Settings.

## How it works

1. **Import.** Muteify reads the track list from Spotify's public embed page or from the
   YouTube Music web client. Only metadata is stored: titles, artists, albums, durations
   and cover URLs.
2. **Match.** Each track is searched on YouTube Music. Candidates are scored on title
   (45%), artist (30%) and duration (25%); a bad score on any of them vetoes the match.
   Results are cached per track.
3. **Play.** The matched video plays in YouTube's official IFrame player, inside the app's
   window. Streaming downloads no audio.

For the details, see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Known limitations

- **Offline downloads:** they depend on YouTube's undocumented clients. When YouTube changes
  them, downloads can stop working until Muteify is updated. Streaming is not affected.
- **Lyrics:** LRCLIB is community-run. Some songs have no lyrics or only unsynced text,
  and live versions may drift from the studio timing.
- **Spotify:** without login, the public page lists at most 100 tracks; Muteify warns when
  a playlist has more. Private playlists and `spotify.link` short links do not work.
- **YouTube:** only public and unlisted lists. Mixes (`RD…`), Liked videos and Watch later
  are personal and are refused.
- Ads, when YouTube serves them, play as audio. Muteify does not block them.
- **Podcasts:** episodes are not saved to the library and have no lyrics or like button.
- The YouTube Music web client is not a documented API and may change without notice.

## Building from source

Requirements: Windows 10 or 11, and [Rust](https://rustup.rs) 1.91 or newer with the MSVC
toolchain, [CMake](https://cmake.org) and [LLVM](https://releases.llvm.org), whose `libclang` is
found through `LIBCLANG_PATH` when it is not in the `PATH`.

```powershell
git clone https://github.com/vitorferreira9/Muteify-Desktop.git
cd Muteify-Desktop
cargo test
cargo run
```

Set `MUTEIFY_HOME` to another folder to try things without touching your library.

To make the installer:

```powershell
cargo install cargo-packager --locked
cargo packager --release
```

It is written to `dist`.

### Tech stack

| Area | Library |
| --- | --- |
| UI | Dioxus (WebView2 through wry and tao) |
| Storage | SQLite (rusqlite), JSON settings |
| Network | reqwest, axum for the local player page |
| Playback | YouTube IFrame API, `<audio>` for files |
| Windows | souvlaki (media controls), windows-rs |
| Installer | cargo-packager, WiX Toolset (MSI) |

## Releases

Releases are automated with [Release Please](https://github.com/googleapis/release-please).
Commits on `main` follow [Conventional Commits](https://www.conventionalcommits.org)
(`feat:`, `fix:`), and Release Please keeps a release pull request with the next version
and its changelog. Merging it tags the version, and
[`release.yml`](.github/workflows/release.yml) runs the tests, builds the installer and
attaches it to the release. See [CONTRIBUTING.md](CONTRIBUTING.md#releases) for the
details.

**Updates.** Installed copies check the latest release when their window gets the focus (at
most every 30 minutes), download the new installer and verify its SHA-256. Muteify offers to
install it and open again, or installs it by itself when you quit the app. You can turn this
off in Settings.

## Contributing

Bug reports, ideas and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md)
before you start.

## Disclaimer

Muteify is an independent project. It is not affiliated with, endorsed by or sponsored by
Spotify, YouTube or Google. All trademarks belong to their owners.

Muteify does not redistribute audio. Streaming goes through YouTube's official embedded
player, which Muteify keeps out of sight so that only the cover art is shown. This goes
against YouTube's embed guidelines and is a deliberate choice of this project; YouTube may
refuse or limit this use at any time. Keeping songs offline is optional, and YouTube's terms
do not allow it. Track lists are read from public pages and undocumented web clients that
can change or stop working. Use Muteify in line with the terms of the services involved.

## License

Muteify is free software, released under the [GNU General Public License v3.0](LICENSE).

The bundled Plus Jakarta Sans typeface is licensed under the
[SIL Open Font License 1.1](docs/licenses/PlusJakartaSans-OFL.txt). Most icons come from
Google's [Material Icons](https://github.com/google/material-design-icons), under the Apache
License 2.0.
