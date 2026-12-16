//! The app's own types. What the online catalog returns is built into these, so a change on a
//! service's side stays in the module that reads it.

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Debug)]
pub struct Track {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub artwork: Option<String>,
    pub favorite: bool,
}

/// A track in a playlist; its place in the list lets duplicates coexist. `user_added`: the
/// user added it to an imported playlist, so it is theirs to move or remove.
#[derive(Clone, PartialEq, Debug)]
pub struct PlaylistEntry {
    pub track: Track,
    pub user_added: bool,
    /// Its place in the playlist's own order, whatever order it is shown in.
    pub place: usize,
    /// When it joined the playlist, in milliseconds.
    pub added_at: i64,
    /// "2000-01-31", or only the year; None while unknown.
    pub released: Option<String>,
}

/// What the songs of a playlist are sorted by.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SortBy {
    /// The playlist's own order, which the user can change.
    #[default]
    Custom,
    Title,
    Artist,
    Album,
    Added,
    Released,
    Duration,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Sort {
    pub by: SortBy,
    pub descending: bool,
}

impl Sort {
    /// `by` in the direction it is most useful in: dates start with the latest.
    pub fn new(by: SortBy) -> Self {
        Self { by, descending: matches!(by, SortBy::Added | SortBy::Released) }
    }
    /// What choosing `by` does: another sort, or the same one the other way around.
    pub fn choose(self, by: SortBy) -> Self {
        if self.by == by && by != SortBy::Custom { Self { by, descending: !self.descending } } else { Self::new(by) }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub source_label: String,
    /// The cover shown: the user's own image, else `auto_artwork`.
    pub artwork: Option<String>,
    /// The cover it has by itself, from its source or its songs.
    pub auto_artwork: Option<String>,
    pub track_count: i64,
    pub total_duration_ms: i64,
    /// Made in Muteify, not imported: no source to sync, and tracks can be added to it.
    pub local: bool,
    pub pinned: bool,
    /// When it was pinned, for the order of the pinned ones.
    pub pinned_at: Option<i64>,
    pub folder_id: Option<i64>,
    /// Its place in the library on the left, once the user arranged it.
    pub position: Option<i64>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub playlist_count: i64,
    pub pinned_at: Option<i64>,
    pub position: Option<i64>,
}

/// Names a playlist or a folder in the library on the left: "playlist-5", "folder-2".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShelfId {
    Folder(i64),
    Playlist(i64),
}

impl std::fmt::Display for ShelfId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShelfId::Folder(id) => write!(f, "folder-{id}"),
            ShelfId::Playlist(id) => write!(f, "playlist-{id}"),
        }
    }
}

impl ShelfId {
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, id) = text.split_once('-')?;
        let id = id.parse().ok()?;
        match kind {
            "folder" => Some(ShelfId::Folder(id)),
            "playlist" => Some(ShelfId::Playlist(id)),
            _ => None,
        }
    }
}

/// A line of the library on the left.
#[derive(Clone, PartialEq, Debug)]
pub enum Shelved {
    Folder(Folder),
    Playlist(PlaylistSummary),
}

impl Shelved {
    pub fn id(&self) -> ShelfId {
        match self {
            Shelved::Folder(f) => ShelfId::Folder(f.id),
            Shelved::Playlist(p) => ShelfId::Playlist(p.id),
        }
    }
    pub fn pinned(&self) -> bool {
        match self {
            Shelved::Folder(f) => f.pinned_at.is_some(),
            Shelved::Playlist(p) => p.pinned,
        }
    }
    fn position(&self) -> Option<i64> {
        match self {
            Shelved::Folder(f) => f.position,
            Shelved::Playlist(p) => p.position,
        }
    }
}

/// The folder a playlist is listed in: a folder that is gone counts as none.
pub fn folder_of(playlist: &PlaylistSummary, folders: &[Folder]) -> Option<i64> {
    playlist.folder_id.filter(|id| folders.iter().any(|f| f.id == *id))
}

/// What `folder` lists, or the top level when None, in order: the pinned first, then what the
/// user has not placed yet, then the rest as the user arranged it.
pub fn shelf(playlists: &[PlaylistSummary], folders: &[Folder], folder: Option<i64>) -> Vec<Shelved> {
    let top = folders.iter().filter(|_| folder.is_none()).cloned().map(Shelved::Folder);
    let inside = playlists.iter().filter(|p| folder_of(p, folders) == folder).cloned().map(Shelved::Playlist);
    let mut all: Vec<Shelved> = top.chain(inside).collect();
    all.sort_by_key(|s| (!s.pinned(), s.position()));
    all
}

#[derive(Clone, PartialEq, Debug)]
pub struct AlbumSummary {
    pub id: i64,
    pub title: String,
    pub artist: Option<String>,
    pub track_count: i64,
    pub artwork: Option<String>,
}

/// A Home mix: YouTube Music's radio from the artist's most played song.
#[derive(Clone, PartialEq, Debug)]
pub struct MixSeed {
    pub artist_id: i64,
    pub artist: String,
    pub seed_track_id: i64,
    pub artwork: Option<String>,
}

/// Services playlists can be imported from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
    Spotify,
    YouTube,
    YouTubeMusic,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Spotify, Provider::YouTube, Provider::YouTubeMusic];
    /// What the database stores.
    pub fn id(self) -> &'static str {
        match self {
            Provider::Spotify => "spotify",
            Provider::YouTube => "youtube",
            Provider::YouTubeMusic => "youtube_music",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Provider::Spotify => "Spotify",
            Provider::YouTube => "YouTube",
            Provider::YouTubeMusic => "YouTube Music",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// Metadata of one track as read from an import source, before it is saved or matched.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ImportedTrack {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub provider: Option<Provider>,
    pub external_id: Option<String>,
    pub artwork: Option<String>,
}

/// Playlist metadata read from a provider, shown for confirmation before it is saved.
#[derive(Clone, PartialEq, Debug)]
pub struct ImportedPlaylist {
    pub title: String,
    pub owner: Option<String>,
    pub artwork: Option<String>,
    pub provider: Provider,
    pub source_url: String,
    pub tracks: Vec<ImportedTrack>,
    /// Entries skipped because they are private, deleted or unavailable.
    pub skipped: usize,
    /// True when the provider caps what can be read and the list has more tracks.
    pub truncated: bool,
    /// Track count the provider reports for a truncated list, when known.
    pub total_available: Option<usize>,
    /// Shared from another Muteify: saved as a playlist of the user's own.
    pub shared: bool,
}

/// One song or video as the catalog lists it in playlists and search results.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RemoteSong {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub thumbnail: Option<String>,
    /// Official audio track, the cleanest source for a song.
    pub is_song: bool,
    /// Sent by a user rather than by the artist or label: covers, live takes, rarities.
    pub is_upload: bool,
    /// The album's page, when the catalog links it.
    pub album_id: Option<String>,
    /// Names and pages of the artists the catalog links.
    pub artist_ids: Vec<(String, String)>,
}

impl RemoteSong {
    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }
}

/// A public playlist read in full (up to a page limit).
#[derive(Clone, PartialEq, Debug)]
pub struct RemotePlaylist {
    pub title: String,
    pub owner: Option<String>,
    pub thumbnail: Option<String>,
    pub songs: Vec<RemoteSong>,
    pub skipped: usize,
    pub truncated: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RemoteArtist {
    pub browse_id: String,
    pub name: String,
    pub thumbnail: Option<String>,
    pub subtitle: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RemoteAlbum {
    pub browse_id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RemoteArtistPage {
    pub name: String,
    pub banner: Option<String>,
    pub listeners: Option<String>,
    pub top_songs: Vec<RemoteSong>,
    /// Playlist with the full list of top songs, when the catalog offers one.
    pub top_songs_browse_id: Option<String>,
    /// Titled rows of releases: "Álbuns", "Singles e EPs".
    pub shelves: Vec<(String, Vec<RemoteAlbum>)>,
    pub related: Vec<RemoteArtist>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RemoteAlbumPage {
    pub title: String,
    pub artist: Option<String>,
    pub artist_browse_id: Option<String>,
    pub kind: Option<String>,
    pub meta: Option<String>,
    pub thumbnail: Option<String>,
    pub tracks: Vec<RemoteSong>,
}

/// A genre of "Moods & genres"; `color` is its RGB accent.
#[derive(Clone, PartialEq, Debug)]
pub struct RemoteGenre {
    pub title: String,
    pub color: Option<u32>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RemoteChart {
    pub browse_id: String,
    pub title: String,
    pub thumbnail: Option<String>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct RemoteCharts {
    pub playlists: Vec<RemoteChart>,
    pub artists: Vec<RemoteArtist>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RemotePodcast {
    pub browse_id: String,
    pub title: String,
    pub author: Option<String>,
    pub thumbnail: Option<String>,
}

/// One episode of a podcast; it plays like a song, through its video.
#[derive(Clone, PartialEq, Debug)]
pub struct RemoteEpisode {
    pub video_id: String,
    pub title: String,
    pub description: Option<String>,
    pub published: Option<String>,
    pub duration_ms: Option<i64>,
    pub thumbnail: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RemotePodcastPage {
    pub podcast: RemotePodcast,
    pub description: Option<String>,
    pub episodes: Vec<RemoteEpisode>,
    /// Token for the next, older episodes; None when all are shown.
    pub more: Option<String>,
}

/// What a search is limited to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SearchKind {
    Songs,
    Videos,
    Artists,
    Podcasts,
}
