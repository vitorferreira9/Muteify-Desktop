//! The app's own types. What the online catalog returns is built into these, so a change on a
//! service's side stays in the module that reads it.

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
}

#[derive(Clone, PartialEq, Debug)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub source_label: String,
    pub artwork: Option<String>,
    pub track_count: i64,
    pub total_duration_ms: i64,
    /// Made in Muteify, not imported: no source to sync, and tracks can be added to it.
    pub local: bool,
    pub pinned: bool,
    /// When it was pinned, for the order of the pinned ones.
    pub pinned_at: Option<i64>,
    pub folder_id: Option<i64>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub playlist_count: i64,
    pub pinned_at: Option<i64>,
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
#[derive(Clone, PartialEq, Debug)]
pub struct RemoteSong {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub thumbnail: Option<String>,
    /// Official audio track, the cleanest source for a song.
    pub is_song: bool,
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
