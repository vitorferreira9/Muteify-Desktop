//! What the assistant can do, and nothing else: each tool is one the model may call, and each call
//! becomes a step the chat shows.

use std::collections::HashSet;
use std::sync::Arc;

use rand::RngExt;
use serde_json::{json, Value};

use super::wire::{Call, ToolSpec};
use crate::app::app;
use crate::core::prefs::LIKED;
use crate::core::strings::{t, tf};
use crate::data::library::Deleted;
use crate::data::youtube;
use crate::jam;
use crate::model::{PlaylistSummary, Provider, RemoteSong, SearchKind, Track};
use crate::player::queue::{Origin, OriginKind, QueueItem, Repeat, Shuffle};

/// Songs returned for each search.
const PER_SEARCH: usize = 4;
const MAX_SEARCHES: usize = 30;
/// Songs of a playlist the model is shown.
const MAX_LISTED: usize = 300;
/// The play history calls what the assistant started this.
const SOURCE: &str = "assistant";

pub fn specs() -> Vec<ToolSpec> {
    let tool = |name, description, properties: Value, required: &[&str]| ToolSpec {
        name,
        description,
        schema: json!({ "type": "object", "properties": properties, "required": required }),
    };
    let refs = json!({ "type": "array", "items": { "type": "string" }, "description": "Song refs from earlier results, such as \"s3\"" });
    let id = json!({ "type": "integer", "description": "Playlist id from list_playlists; 0 is the liked songs" });
    let positions = |what: &str| json!({ "type": "array", "items": { "type": "integer" }, "description": what });
    vec![
        tool(
            "search_songs",
            "Searches the catalog. Send one query per song wanted (\"title artist\"), all in one call. Returns refs to use with the other tools.",
            json!({ "queries": { "type": "array", "items": { "type": "string" } } }),
            &["queries"],
        ),
        tool(
            "play",
            "Plays now, replacing the queue. Give either refs, or playlist_id to play a playlist of the library.",
            json!({ "refs": refs, "playlist_id": id, "shuffle": { "type": "boolean" } }),
            &[],
        ),
        tool("add_to_queue", "Adds songs to the queue without interrupting.", json!({ "refs": refs, "next": { "type": "boolean", "description": "Right after the current song" } }), &["refs"]),
        tool(
            "player_control",
            "Controls the player.",
            json!({
                "action": { "type": "string", "enum": ["pause", "resume", "next", "previous", "stop", "shuffle_on", "shuffle_off", "repeat_off", "repeat_all", "repeat_one", "volume"] },
                "volume": { "type": "integer", "description": "0 to 100, with action \"volume\"" },
            }),
            &["action"],
        ),
        tool("get_state", "What plays now, the next songs of the queue and the volume.", json!({}), &[]),
        tool("list_playlists", "The playlists of the user's library.", json!({}), &[]),
        tool("get_playlist", "The songs of a playlist, each with its position and a ref.", json!({ "playlist_id": id }), &["playlist_id"]),
        tool("get_taste", "The user's main artists, recently played songs and liked songs. Use it for suggestions.", json!({}), &[]),
        tool(
            "create_playlist",
            "Creates a playlist with these songs, in this order.",
            json!({ "name": { "type": "string" }, "description": { "type": "string" }, "refs": refs }),
            &["name", "refs"],
        ),
        tool(
            "edit_playlist",
            "Changes a playlist: rename, add, remove or reorder songs. To organize it, send new_order with every current position, each once, in the order wanted. Do not send new_order together with remove_positions.",
            json!({
                "playlist_id": id,
                "name": { "type": "string" },
                "description": { "type": "string" },
                "add_refs": refs,
                "remove_positions": positions("Positions to take out"),
                "new_order": positions("All current positions, reordered"),
            }),
            &["playlist_id"],
        ),
    ]
}

#[derive(Clone)]
pub enum Song {
    Remote(RemoteSong),
    Saved(Track),
}

impl Song {
    fn item(&self) -> QueueItem {
        match self {
            Song::Remote(song) => app().radio.queue_item(song, false),
            Song::Saved(track) => QueueItem::from(track),
        }
    }
    fn face(&self) -> Face {
        match self {
            Song::Remote(s) => Face { title: s.title.clone(), artist: s.artist_line(), artwork: s.thumbnail.clone() },
            Song::Saved(t) => Face { title: t.title.clone(), artist: t.artist.clone(), artwork: t.artwork.clone() },
        }
    }
}

/// The songs the conversation spoke of, so that the model names them by a short ref.
#[derive(Default)]
pub struct Refs(Vec<Song>);

impl Refs {
    fn add(&mut self, song: Song) -> (String, Face) {
        let face = song.face();
        self.0.push(song);
        (format!("s{}", self.0.len()), face)
    }
    fn get(&self, refs: &[String]) -> Result<Vec<Song>, String> {
        refs.iter()
            .map(|r| {
                let index = r.strip_prefix('s').and_then(|n| n.parse::<usize>().ok()).and_then(|n| n.checked_sub(1));
                index.and_then(|i| self.0.get(i)).cloned().ok_or_else(|| format!("unknown ref {r}: search or list again"))
            })
            .collect()
    }
}

/// A song as the chat draws it.
#[derive(Clone, PartialEq, Debug)]
pub struct Face {
    pub title: String,
    pub artist: String,
    pub artwork: Option<String>,
}

/// What the chat shows of one call.
#[derive(Clone, PartialEq)]
pub struct Step {
    /// The tool's name, which picks the icon.
    pub tool: String,
    pub title: String,
    pub detail: Option<String>,
    pub songs: Vec<Face>,
    /// A playlist the user can open from the step.
    pub playlist: Option<(i64, String)>,
    /// What was removed, to take it back.
    pub removed: Option<Arc<Deleted>>,
    pub done: bool,
    pub failed: bool,
}

/// The step as it starts, before the tool runs.
pub fn step_of(call: &Call) -> Step {
    let input = &call.input;
    let playlist = input["playlist_id"].as_i64().and_then(|id| playlist_name(id));
    let name = || playlist.clone().unwrap_or_default();
    let title = match call.name.as_str() {
        "search_songs" => t("ai_step_search"),
        "play" => t("ai_step_play"),
        "add_to_queue" => t("ai_step_queue"),
        "player_control" => t("ai_step_control"),
        "get_state" => t("ai_step_state"),
        "list_playlists" => t("ai_step_playlists"),
        "get_playlist" => tf("ai_step_playlist", &[&name()]),
        "get_taste" => t("ai_step_taste"),
        "create_playlist" => tf("ai_step_create", &[&input["name"].as_str().unwrap_or_default()]),
        "edit_playlist" => tf("ai_step_edit", &[&name()]),
        other => other.to_string(),
    };
    Step { tool: call.name.clone(), title, detail: None, songs: Vec::new(), playlist: None, removed: None, done: false, failed: false }
}

fn playlist_name(id: i64) -> Option<String> {
    if id == LIKED {
        return Some(t("ai_liked"));
    }
    app().library.playlist(id).ok().flatten().map(|p| p.name)
}

pub async fn run(call: &Call, refs: &mut Refs, step: &mut Step) -> Result<Value, String> {
    let input = &call.input;
    if input.is_string() {
        return Err("the arguments were not valid JSON".into());
    }
    match call.name.as_str() {
        "search_songs" => search(input, refs, step).await,
        "play" => play(input, refs, step),
        "add_to_queue" => {
            let songs = refs.get(&strings(&input["refs"]))?;
            let next = input["next"].as_bool().unwrap_or(false);
            step.songs = songs.iter().map(Song::face).collect();
            let items: Vec<QueueItem> = songs.iter().map(Song::item).collect();
            // Each goes right after the current one, so the last goes first.
            if next {
                items.into_iter().rev().for_each(|item| app().player.enqueue(item, true));
            } else {
                items.into_iter().for_each(|item| app().player.enqueue(item, false));
            }
            Ok(json!({ "added": songs.len() }))
        }
        "player_control" => control(input, step),
        "get_state" => Ok(state(step)),
        "list_playlists" => {
            let playlists = app().library.playlists().map_err(failed)?;
            let liked = app().library.favorites().map_err(failed)?.len();
            step.detail = Some(playlists.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" · "));
            let list: Vec<Value> = playlists.iter().map(|p| json!({ "playlist_id": p.id, "name": p.name, "songs": p.track_count, "imported": !p.local })).collect();
            Ok(json!({ "liked_songs": { "playlist_id": LIKED, "songs": liked }, "playlists": list }))
        }
        "get_playlist" => list_songs(input, refs, step),
        "get_taste" => taste(refs),
        "create_playlist" => create(input, refs, step),
        "edit_playlist" => edit(input, refs, step),
        other => Err(format!("there is no tool {other}")),
    }
}

fn failed(error: rusqlite::Error) -> String {
    log::error!("assistant: library failed: {error}");
    "the library could not do it".into()
}

fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::Array(list) => list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        // Small models send one where a list is asked.
        Value::String(one) => vec![one.clone()],
        _ => Vec::new(),
    }
}

fn numbers(value: &Value) -> Vec<usize> {
    let number = |v: &Value| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).map(|n| n as usize);
    value.as_array().map(|list| list.iter().filter_map(number).collect()).unwrap_or_default()
}

fn listed(id: &str, face: &Face) -> Value {
    json!({ "ref": id, "title": face.title, "artist": face.artist })
}

async fn search(input: &Value, refs: &mut Refs, step: &mut Step) -> Result<Value, String> {
    let mut queries = strings(&input["queries"]);
    queries.retain(|q| !q.trim().is_empty());
    queries.truncate(MAX_SEARCHES);
    if queries.is_empty() {
        return Err("queries is empty".into());
    }
    step.detail = Some(queries.join(" · "));
    let found = futures_util::future::join_all(queries.iter().map(|q| youtube::search(q, SearchKind::Songs))).await;
    let mut results = Vec::new();
    for (query, songs) in queries.iter().zip(found) {
        match songs {
            Ok(songs) => {
                let mut list = Vec::new();
                for (i, song) in songs.into_iter().take(PER_SEARCH).enumerate() {
                    let (id, face) = refs.add(Song::Remote(song));
                    list.push(listed(&id, &face));
                    if i == 0 {
                        step.songs.push(face);
                    }
                }
                results.push(json!({ "query": query, "songs": list }));
            }
            Err(e) => results.push(json!({ "query": query, "error": e.to_string() })),
        }
    }
    if step.songs.is_empty() {
        return Err("nothing found".into());
    }
    Ok(json!({ "results": results }))
}

/// As a guest of a jam, what plays is the host's to choose.
fn guest() -> Result<(), String> {
    match *app().jam.watch().borrow() {
        jam::State::Guest { .. } => Err("the user is a guest in a jam: only the host chooses what plays".into()),
        _ => Ok(()),
    }
}

fn set_shuffle(on: bool) {
    let want = if on { Shuffle::On } else { Shuffle::Off };
    for _ in 0..2 {
        if app().player.state().shuffle != want {
            app().player.cycle_shuffle();
        }
    }
}

fn play(input: &Value, refs: &mut Refs, step: &mut Step) -> Result<Value, String> {
    guest()?;
    let shuffle = input["shuffle"].as_bool();
    let (items, source, origin) = if let Some(id) = input["playlist_id"].as_i64() {
        let name = playlist_name(id).ok_or("there is no such playlist")?;
        let entries = if id == LIKED { app().library.favorites() } else { app().library.playlist_entries(id) }.map_err(failed)?;
        step.songs = entries.iter().map(|e| Song::Saved(e.track.clone()).face()).collect();
        let items: Vec<QueueItem> = entries.iter().map(|e| QueueItem::from(&e.track)).collect();
        if id != LIKED {
            step.playlist = Some((id, name.clone()));
        }
        let source = if id == LIKED { "liked".to_string() } else { format!("playlist:{id}") };
        (items, source, Some(Origin { kind: OriginKind::Playlist, name }))
    } else {
        let songs = refs.get(&strings(&input["refs"]))?;
        step.songs = songs.iter().map(Song::face).collect();
        (songs.iter().map(Song::item).collect(), SOURCE.to_string(), None)
    };
    if items.is_empty() {
        return Err("there are no songs to play".into());
    }
    let count = items.len();
    let start = if shuffle == Some(true) { rand::rng().random_range(0..count) } else { 0 };
    app().player.play(items, start, Some(source), origin);
    if let Some(on) = shuffle {
        set_shuffle(on);
    }
    Ok(json!({ "playing": count }))
}

fn control(input: &Value, step: &mut Step) -> Result<Value, String> {
    let player = &app().player;
    let action = input["action"].as_str().unwrap_or_default();
    // Pausing and the volume are the guest's own.
    if !matches!(action, "pause" | "resume" | "volume") {
        guest()?;
    }
    match action {
        "pause" => player.pause(),
        "resume" => player.resume(),
        "next" => player.next(),
        "previous" => player.previous(false),
        "stop" => player.stop(),
        "shuffle_on" => set_shuffle(true),
        "shuffle_off" => set_shuffle(false),
        "repeat_off" | "repeat_all" | "repeat_one" => {
            let want = match action {
                "repeat_off" => Repeat::Off,
                "repeat_all" => Repeat::All,
                _ => Repeat::One,
            };
            for _ in 0..2 {
                if player.state().repeat != want {
                    player.cycle_repeat();
                }
            }
        }
        "volume" => {
            let volume = input["volume"].as_u64().ok_or("volume is missing")?.min(100);
            player.set_volume(volume as f64 / 100.0);
        }
        _ => return Err("unknown action".into()),
    }
    let mut label = t(&format!("ai_action_{action}"));
    if action == "volume" {
        label = format!("{label} {}%", input["volume"].as_u64().unwrap_or(0).min(100));
    }
    step.detail = Some(label);
    Ok(json!({ "done": action }))
}

fn state(step: &mut Step) -> Value {
    let state = app().player.state();
    let song = |i: &QueueItem| json!({ "title": i.title, "artist": i.artist });
    let current = state.current();
    step.detail = current.map(|c| format!("{} · {}", c.title, c.artist));
    json!({
        "now": current.map(song),
        "playing": state.is_playing(),
        "next": state.queue.iter().skip(state.index + 1).take(10).map(song).collect::<Vec<_>>(),
        "volume": (app().prefs.get().volume_level * 100.0).round(),
    })
}

fn list_songs(input: &Value, refs: &mut Refs, step: &mut Step) -> Result<Value, String> {
    let id = input["playlist_id"].as_i64().ok_or("playlist_id is missing")?;
    let name = playlist_name(id).ok_or("there is no such playlist")?;
    let entries = if id == LIKED { app().library.favorites() } else { app().library.playlist_entries(id) }.map_err(failed)?;
    let total = entries.len();
    let songs: Vec<Value> = entries
        .into_iter()
        .take(MAX_LISTED)
        .map(|entry| {
            let (position, album, released) = (entry.place, entry.track.album.clone(), entry.released);
            let (song, face) = refs.add(Song::Saved(entry.track));
            json!({ "position": position, "ref": song, "title": face.title, "artist": face.artist, "album": album, "released": released })
        })
        .collect();
    step.detail = Some(tf("ai_count", &[&total]));
    if id != LIKED {
        step.playlist = Some((id, name.clone()));
    }
    Ok(json!({ "name": name, "total": total, "songs": songs }))
}

fn taste(refs: &mut Refs) -> Result<Value, String> {
    let library = &app().library;
    let artists = library.main_artists(20).map_err(failed)?;
    let mut songs = |tracks: Vec<Track>| -> Vec<Value> {
        tracks
            .into_iter()
            .map(|track| {
                let (id, face) = refs.add(Song::Saved(track));
                listed(&id, &face)
            })
            .collect()
    };
    let recent = songs(library.recently_played(25).map_err(failed)?);
    let liked = songs(library.favorites().map_err(failed)?.into_iter().take(25).map(|e| e.track).collect());
    Ok(json!({ "main_artists": artists, "recently_played": recent, "liked": liked }))
}

fn add(playlist: i64, songs: &[Song]) -> Result<(), String> {
    for song in songs {
        match song {
            Song::Saved(track) => app().library.add_to_playlist(playlist, track.id),
            Song::Remote(remote) => app().library.add_imported_to_playlist(playlist, &youtube::to_track(remote, Provider::YouTubeMusic, None)),
        }
        .map_err(failed)?;
    }
    Ok(())
}

fn create(input: &Value, refs: &mut Refs, step: &mut Step) -> Result<Value, String> {
    let name = input["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).ok_or("name is missing")?;
    // Checked before the playlist exists, so that a wrong ref leaves none behind.
    let songs = refs.get(&strings(&input["refs"]))?;
    if songs.is_empty() {
        return Err("refs is empty: search for the songs first".into());
    }
    let id = app().library.create_playlist(name).map_err(failed)?;
    add(id, &songs)?;
    if let Some(description) = input["description"].as_str() {
        app().library.edit_playlist(id, name, description).map_err(failed)?;
    }
    step.songs = songs.iter().map(Song::face).collect();
    step.playlist = Some((id, name.to_string()));
    Ok(json!({ "playlist_id": id, "songs": songs.len() }))
}

/// Whether `order` names each of `count` positions once.
fn is_order(order: &[usize], count: usize) -> bool {
    order.len() == count && order.iter().all(|p| *p < count) && order.iter().collect::<HashSet<_>>().len() == count
}

fn edit(input: &Value, refs: &mut Refs, step: &mut Step) -> Result<Value, String> {
    let id = input["playlist_id"].as_i64().ok_or("playlist_id is missing")?;
    if id == LIKED {
        return Err("the liked songs cannot be edited here".into());
    }
    let playlist: PlaylistSummary = app().library.playlist(id).map_err(failed)?.ok_or("there is no such playlist")?;
    // Everything is checked before anything changes.
    let adding = refs.get(&strings(&input["add_refs"]))?;
    let removing = numbers(&input["remove_positions"]);
    let order = numbers(&input["new_order"]);
    let entries = app().library.playlist_entries(id).map_err(failed)?;
    if !removing.is_empty() && !order.is_empty() {
        return Err("send new_order or remove_positions, not both".into());
    }
    if !order.is_empty() && !is_order(&order, entries.len()) {
        return Err(format!("new_order must list each position from 0 to {} once", entries.len().saturating_sub(1)));
    }
    if removing.iter().any(|p| *p >= entries.len()) {
        return Err("remove_positions has a position that does not exist".into());
    }
    if !playlist.local && removing.iter().any(|p| !entries[*p].user_added) {
        return Err("this playlist is imported: only songs the user added can be removed. Offer to create a copy instead".into());
    }
    let mut done = Vec::new();
    if !order.is_empty() {
        app().library.reorder_playlist(id, &order).map_err(failed)?;
        step.songs = order.iter().map(|p| Song::Saved(entries[*p].track.clone()).face()).collect();
        done.push(t("ai_done_reordered"));
    }
    if !removing.is_empty() {
        step.songs = removing.iter().map(|p| Song::Saved(entries[*p].track.clone()).face()).collect();
        step.removed = Some(Arc::new(app().library.remove_songs(id, &removing).map_err(failed)?));
        done.push(tf("ai_done_removed", &[&step.songs.len()]));
    }
    if !adding.is_empty() {
        add(id, &adding)?;
        step.songs.extend(adding.iter().map(Song::face));
        done.push(tf("ai_done_added", &[&adding.len()]));
    }
    let new_name = input["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
    let description = input["description"].as_str();
    if new_name.is_some() || description.is_some() {
        let name = new_name.unwrap_or(&playlist.name);
        app().library.edit_playlist(id, name, description.or(playlist.description.as_deref()).unwrap_or_default()).map_err(failed)?;
        done.push(t("ai_done_renamed"));
    }
    if done.is_empty() {
        return Err("nothing to change".into());
    }
    step.detail = Some(done.join(" · "));
    step.playlist = Some((id, new_name.unwrap_or(&playlist.name).to_string()));
    Ok(json!({ "done": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_names_every_position_once() {
        assert!(is_order(&[2, 0, 1], 3));
        assert!(!is_order(&[0, 1], 3));
        assert!(!is_order(&[0, 0, 1], 3));
        assert!(!is_order(&[0, 1, 3], 3));
    }
}
