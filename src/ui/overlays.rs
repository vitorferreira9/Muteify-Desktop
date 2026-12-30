//! The menus and dialogs opened over the app, one at a time.

use dioxus::desktop::window;
use dioxus::prelude::*;

use super::icons::*;
use super::kit::*;
use super::selection::SelectionMenu;
use super::state::*;
use super::voice;
use super::{importer, jam, player, playlist};
use crate::app::app;
use crate::core::strings::{self, plural, t, tf, Language};
use crate::core::text::{self, file_size, song_count};
use crate::core::info::VERSION;
use crate::core::{rt, user_message};
use crate::data::covers::OWN_PREFIX;
use crate::data::downloads::Quality;
use crate::data::library::Deleted;
use crate::data::news;
use crate::data::radio::{self, VersionKind};
use crate::data::share::{self, Shared};
use crate::model::{Folder, PlaylistSummary, ShelfId, Track};
use crate::player::queue::QueueItem;
use crate::voice::whisper;

#[component]
pub fn Overlays() -> Element {
    let Some(open) = OVERLAY() else { return rsx! {} };
    match open {
        Overlay::Track(song) => rsx! { TrackMenu { song } },
        Overlay::NewPlaylistFor(song) => rsx! {
            NameDialog { title: t("new_playlist"), placeholder: t("playlist_name"), action: t("action_create"),
                confirm: move |name: String| {
                    close();
                    let created = tf("search_playlist_created", &[&name]);
                    act(song.item.clone(), created, move |id| {
                        let playlist = app().library.create_playlist(&name)?;
                        Ok(app().library.add_to_playlist(playlist, id)?)
                    });
                },
            }
        },
        Overlay::Selection => rsx! { SelectionMenu {} },
        Overlay::NewPlaylistForMany(tracks) => rsx! {
            NameDialog { title: t("new_playlist"), placeholder: t("playlist_name"), action: t("action_create"),
                confirm: move |name: String| {
                    close();
                    let library = &app().library;
                    change(library.create_playlist(&name).and_then(|playlist| library.add_all_to_playlist(playlist, &tracks)));
                    toast(tf("search_playlist_created", &[&name]));
                },
            }
        },
        Overlay::Versions { title, artist } => rsx! { Versions { title, artist } },
        Overlay::Playlist { playlist, folders } => rsx! { PlaylistMenu { playlist, folders } },
        Overlay::Create => rsx! {
            Menu {
                MenuOption { label: t("new_playlist"), shape: O_PLAYLIST_ADD, onclick: move |_| show(Overlay::NewPlaylist) }
                MenuOption { label: t("new_folder"), shape: O_CREATE_NEW_FOLDER, onclick: move |_| show(Overlay::NewFolder(None)) }
                div { class: "menu-divider" }
                MenuOption { label: t("home_import_songs"), shape: O_LIBRARY_ADD,
                    onclick: move |_| {
                        close();
                        super::state::open(Route::Root(Tab::Import));
                    },
                }
            }
        },
        Overlay::Folder(folder) => rsx! { FolderMenu { folder } },
        Overlay::Share { id, name } => rsx! { ShareDialog { id, name } },
        Overlay::EditPlaylist(playlist) => rsx! { EditPlaylist { playlist } },
        Overlay::Sort(id) => rsx! { playlist::SortMenu { id } },
        Overlay::DeletePlaylist(p) => rsx! {
            ConfirmDialog { title: t("delete_playlist_title"), text: tf("delete_playlist_message", &[&p.name]), action: t("action_delete"),
                confirm: move |_| undoable(t("undo_playlist_deleted"), app().library.delete_playlist(p.id)),
            }
        },
        Overlay::MoveToFolder(playlist) => rsx! { MoveToFolder { playlist } },
        Overlay::NewFolder(playlist) => rsx! {
            NameDialog { title: t("new_folder"), placeholder: t("folder_name"), action: t("action_create"),
                confirm: move |name: String| {
                    close();
                    change(new_folder(&name, playlist));
                },
            }
        },
        Overlay::RenameFolder { id, name } => rsx! {
            NameDialog { title: t("rename_folder"), placeholder: t("folder_name"), action: t("action_save"), initial: name,
                confirm: move |name: String| {
                    close();
                    change(app().library.rename_folder(id, &name));
                },
            }
        },
        Overlay::DeleteFolder { id, name } => rsx! {
            ConfirmDialog { title: tf("delete_folder_title", &[&name]), text: t("delete_folder_message"), action: t("action_delete"),
                confirm: move |_| undoable(t("undo_folder_deleted"), app().library.delete_folder(id)),
            }
        },
        Overlay::NewPlaylist => rsx! {
            NameDialog { title: t("new_playlist"), placeholder: t("playlist_name"), action: t("action_create"),
                confirm: move |name: String| {
                    close();
                    match app().library.create_playlist(&name) {
                        Ok(id) => super::state::open(Route::Playlist(id)),
                        Err(e) => log::error!("could not create a playlist: {e}"),
                    }
                },
            }
        },
        Overlay::Quality(playlist) => rsx! { QualityDialog { playlist } },
        Overlay::RemoveDownload(p) => {
            let size = app().downloads.status(p.id).map(|s| s.bytes).unwrap_or(0);
            rsx! {
                ConfirmDialog { title: t("download_remove_title"), text: tf("download_remove_message", &[&p.name, &file_size(size)]), action: t("download_remove_action"),
                    confirm: move |_| change(app().downloads.forget(p.id)),
                }
            }
        }
        Overlay::ClearDownloads => {
            let size = app().downloads.storage().map(|s| s.bytes).unwrap_or(0);
            rsx! {
                ConfirmDialog { title: t("settings_download_clear"), text: tf("settings_download_clear_message", &[&file_size(size)]), action: t("download_remove_action"),
                    confirm: move |_| change(app().downloads.forget_all()),
                }
            }
        }
        Overlay::Country => rsx! {
            ChoiceDialog {
                title: t("explore_choose_country"),
                options: std::iter::once(("ZZ".to_string(), t("region_global"))).chain(COUNTRIES()).collect::<Vec<_>>(),
                selected: crate::data::explore::chosen_country(PREFS.read().explore_country.clone()),
                choose: move |code: String| app().prefs.edit(|p| p.explore_country = Some(code)),
            }
        },
        Overlay::Language => rsx! {
            ChoiceDialog {
                title: t("settings_language"),
                options: Language::ALL.iter().map(|l| (l.tag().to_string(), l.label())).collect::<Vec<_>>(),
                selected: PREFS.read().language.clone(),
                choose: move |tag: String| {
                    strings::set_language(Language::from_tag(&tag));
                    app().prefs.edit(|p| p.language = tag);
                },
            }
        },
        Overlay::YourName => rsx! {
            NameDialog { title: t("settings_your_name"), placeholder: t("settings_name_hint"), action: t("action_save"), initial: PREFS.peek().display_name.clone(), allow_empty: true,
                confirm: move |name: String| {
                    close();
                    app().prefs.edit(|p| p.display_name = name);
                },
            }
        },
        Overlay::Sleep => rsx! { player::SleepMenu {} },
        Overlay::Devices => rsx! { player::DevicesMenu {} },
        Overlay::Jam => rsx! { jam::JamDialog {} },
        Overlay::StartJam => rsx! { jam::StartJam {} },
        Overlay::News => rsx! { NewsDialog {} },
        Overlay::Whisper => rsx! { WhisperDialog {} },
    }
}

fn undoable(done: String, result: rusqlite::Result<Deleted>) {
    match result {
        Ok(deleted) => offer_undo(done, deleted),
        Err(e) => log::error!("could not save: {e}"),
    }
}

/// Does something with a song of the library, saving it there first when it is not, and says
/// how it went.
fn act(item: QueueItem, done: String, work: impl FnOnce(i64) -> anyhow::Result<()> + Send + 'static) {
    dioxus::core::spawn_forever(async move {
        let result = rt::run(async move { work(if item.is_saved() { item.track_id } else { app().radio.track_id_for(&item)? }) }).await;
        match result {
            Ok(()) => toast(done),
            Err(e) => {
                log::warn!("song action failed: {e:#}");
                toast(user_message(&e, &t("error_search")));
            }
        }
    });
}

#[component]
fn TrackMenu(song: Song) -> Element {
    let id = song.item.track_id;
    let liked = use_db(move || if id > 0 { app().library.is_favorite(id) } else { Ok(false) });
    let item = song.item.clone();
    let enqueue = move |next: bool| {
        close();
        app().player.enqueue(item.clone(), next);
        toast(t(if next { "toast_play_next" } else { "toast_added_to_queue" }));
    };
    let enqueue_last = enqueue.clone();
    let enqueue_next = enqueue;
    let (favorite, seed) = (song.item.clone(), song.item.clone());
    // Only the song playing now has a timer and lyrics to open.
    let playing = use_memo({
        let item = song.item.clone();
        move || PLAYBACK.read().current().is_some_and(|now| now.same_song(&item))
    });
    let (title, artist) = (song.credits.title.clone(), song.credits.artist.clone());
    let (album, by) = (song.credits.clone(), song.credits.clone());
    rsx! {
        Menu {
            MenuOption {
                label: t(if liked() { "favorite_remove" } else { "favorite_add" }),
                shape: if liked() { F_FAVORITE } else { O_FAVORITE_BORDER },
                lime: liked(),
                onclick: move |_| {
                    let like = !liked();
                    close();
                    act(favorite.clone(), t(if like { "toast_liked" } else { "toast_unliked" }), move |id| Ok(app().library.set_favorite(id, like)?));
                },
            }
            SubMenu { label: t("add_to_playlist"), shape: O_PLAYLIST_ADD,
                PlaylistPicker {
                    new: Overlay::NewPlaylistFor(song.clone()),
                    choose: {
                        let item = song.item.clone();
                        move |(id, name): (i64, String)| {
                            close();
                            act(item.clone(), tf("search_added_to", &[&name]), move |track| Ok(app().library.add_to_playlist(id, track)?));
                        }
                    },
                }
            }
            if song.playable {
                MenuOption { label: t("play_next"), shape: O_PLAYLIST_PLAY, onclick: move |_| enqueue_next(true) }
                MenuOption { label: t("add_to_queue"), shape: O_QUEUE_MUSIC, onclick: move |_| enqueue_last(false) }
            }
            if playing() {
                SubMenu { label: t("sleep_timer"), shape: O_BEDTIME, {player::sleep_options()} }
            }
            div { class: "menu-divider" }
            if song.playable {
                MenuOption { label: t("play_radio"), shape: O_RADIO, onclick: move |_| play_radio(seed.clone()) }
            }
            MenuOption { label: t("go_to_album"), shape: O_ALBUM, onclick: move |_| album.open_album() }
            for name in text::artists(&by.artist) {
                MenuOption { key: "{name}", label: tf("go_to_artist", &[&name]), shape: F_PERSON,
                    onclick: {
                        let by = by.clone();
                        move |_| by.open_artist(&name)
                    },
                }
            }
            if song.versions {
                MenuOption { label: t("versions_explore"), shape: O_LIBRARY_MUSIC, onclick: move |_| show(Overlay::Versions { title: title.clone(), artist: artist.clone() }) }
            }
            if playing() {
                MenuOption { label: t("lyrics_title"), shape: O_LYRICS,
                    onclick: move |_| {
                        close();
                        super::state::open(Route::Lyrics);
                    },
                }
            }
            if let Some((playlist, index)) = song.remove {
                div { class: "menu-divider" }
                MenuOption { label: t("remove_from_playlist"), shape: O_REMOVE_CIRCLE_OUTLINE, danger: true,
                    onclick: move |_| {
                        close();
                        undoable(plural("undo_songs_removed", 1), app().library.remove_songs(playlist, &[index]));
                    },
                }
            }
        }
    }
}

/// Plays the song and then others like it.
fn play_radio(seed: QueueItem) {
    close();
    dioxus::core::spawn_forever(async move {
        let found = rt::run(async move {
            let track_id = if seed.is_saved() { seed.track_id } else { app().radio.track_id_for(&seed)? };
            let seed = QueueItem { track_id, suggested: false, smart: false, ..seed };
            Ok::<_, anyhow::Error>((track_id, app().radio.mix(seed).await?))
        })
        .await;
        match found {
            Ok((_, queue)) if queue.is_empty() => toast(t("error_radio")),
            Ok((id, queue)) => app().player.play(queue, 0, Some(format!("radio:{id}")), None),
            Err(e) => {
                log::warn!("could not start a radio: {e:#}");
                toast(user_message(&e, "error_radio"));
            }
        }
    });
}

/// The playlists a song can go to, with a field to find one among many.
#[component]
pub fn PlaylistPicker(
    /// What "new playlist" opens.
    new: Overlay,
    choose: EventHandler<(i64, String)>,
) -> Element {
    let playlists = use_db(|| app().library.playlists());
    let filter = use_signal(String::new);
    let wanted = playlist::fold(filter.read().trim());
    let found: Vec<_> = playlists().into_iter().filter(|p| playlist::fold(&p.name).contains(&wanted)).collect();
    rsx! {
        FilterField { value: filter, placeholder: t("playlist_find") }
        MenuOption { label: t("new_playlist"), shape: O_ADD, lime: true, onclick: move |_| show(new.clone()) }
        div { class: "menu-divider" }
        div { class: "scroll",
            if found.is_empty() && !wanted.is_empty() { div { class: "menu-note c2", {t("playlist_find_empty")} } }
            for p in found {
                MenuOption { key: "{p.id}", label: p.name.clone(),
                    onclick: {
                        let (id, name) = (p.id, p.name.clone());
                        move |_| choose.call((id, name.clone()))
                    },
                }
            }
        }
    }
}

fn version_label(kind: VersionKind) -> String {
    t(match kind {
        VersionKind::Studio => "version_studio",
        VersionKind::Video => "version_video",
        VersionKind::Live => "version_live",
        VersionKind::Acoustic => "version_acoustic",
        VersionKind::Remix => "version_remix",
        VersionKind::Instrumental => "version_instrumental",
        VersionKind::Cover => "version_cover",
    })
}

#[component]
fn Versions(title: String, artist: String) -> Element {
    let (name, by) = (title.clone(), artist.clone());
    let (state, _) = use_load("error_search", move || {
        let (name, by) = (name.clone(), by.clone());
        async move { radio::versions(&name, &by).await }
    });
    let playing = PLAYBACK.read().current().and_then(|c| c.video_id.clone());
    rsx! {
        Modal { title: t("versions_title"), subtitle: meta(&[Some(title), Some(artist)]),
            match state() {
                Load::Loading => loading_row(),
                Load::Failed(e) => rsx! { div { class: "px err", style: "padding-top:12px", "{e}" } },
                Load::Ready(found) if found.is_empty() => rsx! { div { class: "px c2", style: "padding-top:12px", {t("versions_empty")} } },
                Load::Ready(found) => rsx! {
                    div { class: "list scroll",
                        for (song, kind) in found {
                            RemoteRow {
                                key: "{song.video_id}",
                                playing: Some(&song.video_id) == playing.as_ref(),
                                subtitle: meta(&[Some(version_label(kind)), Some(song.artist_line())]),
                                exact: true,
                                song: song.clone(),
                                onclick: move |_| {
                                    close();
                                    app().player.play(vec![app().radio.queue_item(&song, true)], 0, Some("search".into()), None);
                                },
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn PlaylistMenu(playlist: PlaylistSummary, folders: bool) -> Element {
    let p = playlist;
    let (id, pinned) = (p.id, p.pinned);
    let (share, edit, moving, delete) = (p.clone(), p.clone(), p.clone(), p.clone());
    rsx! {
        Menu {
            MenuOption { label: t("share_playlist"), shape: O_SHARE, onclick: move |_| show(Overlay::Share { id, name: share.name.clone() }) }
            if p.track_count > 0 {
                MenuOption { label: t("jam_start_with"), shape: F_GROUP, onclick: move |_| jam::start(jam::Source::Playlist(id)) }
            }
            MenuOption { label: t("playlist_details"), shape: O_EDIT, onclick: move |_| show(Overlay::EditPlaylist(edit.clone())) }
            MenuOption {
                label: t(if pinned { "unpin_from_library" } else { "pin_to_library" }),
                shape: O_PUSH_PIN,
                lime: pinned,
                onclick: move |_| {
                    close();
                    change(app().library.pin_playlist(id, !pinned));
                },
            }
            if folders {
                {nudges(ShelfId::Playlist(id))}
                MenuOption { label: t("move_to_folder"), shape: O_DRIVE_FILE_MOVE, onclick: move |_| show(Overlay::MoveToFolder(moving.clone())) }
                if p.folder_id.is_some() {
                    MenuOption { label: t("remove_from_folder"), shape: O_FOLDER_OFF,
                        onclick: move |_| {
                            close();
                            change(app().library.move_to_folder(id, None));
                        },
                    }
                }
            }
            MenuOption { label: t("delete_playlist"), shape: O_DELETE_OUTLINE, danger: true, onclick: move |_| show(Overlay::DeletePlaylist(delete.clone())) }
        }
    }
}

/// Moves a line of the library one place, for those who do not drag it.
fn nudges(id: ShelfId) -> Element {
    let go = move |up: bool| {
        close();
        change(app().library.nudge(id, up));
    };
    rsx! {
        MenuOption { label: t("move_up"), shape: ARROW_UPWARD, onclick: move |_| go(true) }
        MenuOption { label: t("move_down"), shape: F_ARROW_DOWNWARD, onclick: move |_| go(false) }
    }
}

#[component]
fn EditPlaylist(playlist: PlaylistSummary) -> Element {
    let id = playlist.id;
    let name = use_signal(|| playlist.name.clone());
    let mut description = use_signal(|| playlist.description.clone().unwrap_or_default());
    let empty = name.read().trim().is_empty();
    // The user's own image, as it will be saved.
    let before = playlist.artwork.clone().filter(|a| a.starts_with(OWN_PREFIX));
    let mut own = use_signal(|| before.clone());
    let mut failed = use_signal(|| false);
    let save = {
        let before = before.clone();
        move |()| {
            if !name.peek().trim().is_empty() {
                close();
                change(app().library.edit_playlist(id, &name.peek(), &description.peek()));
                if *own.peek() != before {
                    change(app().library.set_own_cover(id, own.peek().as_deref()));
                }
            }
        }
    };
    let choose = move |()| {
        spawn(async move {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title(t("cover_choose"))
                .add_filter(t("cover_files"), &["jpg", "jpeg", "png", "webp", "gif"])
                .set_parent(&window().window);
            let Some(file) = dialog.pick_file().await else { return };
            let path = file.path().to_path_buf();
            let added = rt::run(async move { tokio::task::spawn_blocking(move || app().covers.add_own(&path)).await }).await;
            match added.map_err(anyhow::Error::from).and_then(|r| r) {
                Ok(cover) => {
                    own.set(Some(cover));
                    failed.set(false);
                }
                Err(e) => {
                    log::warn!("could not use the image: {e}");
                    failed.set(true);
                }
            }
        });
    };
    rsx! {
        Dialog {
            title: t("playlist_details"),
            actions: rsx! {
                {cancel_button()}
                TextBtn { label: t("action_save"), disabled: empty, onclick: save.clone() }
            },
            div { class: "row g16", style: "align-items:flex-start",
                div { class: "cover-side",
                    CoverButton { seed: playlist_seed(id), label: playlist.name.clone(), url: own().or(playlist.auto_artwork.clone()), size: 120, onclick: choose }
                    if own.read().is_some() {
                        TextBtn { label: t("cover_remove"), class: "c2", onclick: move |_| own.set(None) }
                    }
                }
                div { class: "col g12 grow",
                    TextField { value: name, placeholder: t("playlist_name"), max: 80, focus: true, onenter: save.clone() }
                    textarea { class: "field area", value: "{description}", placeholder: t("playlist_description"), "aria-label": t("playlist_description"),
                        maxlength: "300", rows: "3", spellcheck: "false", oninput: move |e| description.set(e.value()),
                    }
                }
            }
            if failed() { div { class: "body-s err", role: "alert", {t("cover_error")} } }
        }
    }
}

#[component]
fn FolderMenu(folder: Folder) -> Element {
    let (id, pinned) = (folder.id, folder.pinned_at.is_some());
    let (rename, delete) = (folder.name.clone(), folder.name.clone());
    rsx! {
        Menu {
            MenuOption { label: t(if pinned { "unpin" } else { "pin" }), shape: O_PUSH_PIN, lime: pinned,
                onclick: move |_| {
                    close();
                    change(app().library.pin_folder(id, !pinned));
                },
            }
            {nudges(ShelfId::Folder(id))}
            MenuOption { label: t("action_rename"), shape: O_EDIT, onclick: move |_| show(Overlay::RenameFolder { id, name: rename.clone() }) }
            MenuOption { label: t("delete_folder"), shape: O_DELETE_OUTLINE, danger: true, onclick: move |_| show(Overlay::DeleteFolder { id, name: delete.clone() }) }
        }
    }
}

/// Creates a folder and moves `playlist` into it.
fn new_folder(name: &str, playlist: Option<i64>) -> rusqlite::Result<()> {
    let library = &app().library;
    let before: Vec<i64> = library.folders()?.iter().map(|f| f.id).collect();
    library.create_folder(name)?;
    if let Some(playlist) = playlist {
        let created = library.folders()?.into_iter().find(|f| !before.contains(&f.id));
        library.move_to_folder(playlist, created.map(|f| f.id))?;
    }
    Ok(())
}

#[component]
fn MoveToFolder(playlist: PlaylistSummary) -> Element {
    let folders = use_db(|| app().library.folders());
    let (id, current) = (playlist.id, playlist.folder_id);
    rsx! {
        Dialog { title: tf("move_playlist_title", &[&playlist.name]), actions: cancel_button(),
            div { class: "scroll",
                button { class: "pick lime", onclick: move |_| show(Overlay::NewFolder(Some(id))),
                    span { class: "ico", {icon(O_CREATE_NEW_FOLDER, 24)} }
                    span { class: "title-s", {t("new_folder")} }
                }
                for folder in folders().into_iter().filter(|f| Some(f.id) != current) {
                    button {
                        key: "{folder.id}",
                        class: "pick",
                        onclick: move |_| {
                            close();
                            change(app().library.move_to_folder(id, Some(folder.id)));
                        },
                        span { class: "ico c2", {icon(O_FOLDER, 24)} }
                        span { class: "grow",
                            div { class: "title-s line1", "{folder.name}" }
                            div { class: "body-s c2", {plural("playlist_count", folder.playlist_count)} }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn QualityDialog(playlist: PlaylistSummary) -> Element {
    let id = playlist.id;
    let total = playlist.total_duration_ms;
    rsx! {
        Modal { title: t("download_title"),
            div { class: "c2", {t("download_subtitle")} }
            for quality in Quality::ALL {
                button {
                    key: "{quality.key()}",
                    class: "opt big",
                    onclick: move |_| {
                        close();
                        change(app().downloads.keep(id, quality));
                    },
                    span { class: "lime-disc", style: if quality == Quality::Normal { "" } else { "background:var(--surface-highest);color:var(--lime-soft)" }, {icon(F_ARROW_DOWNWARD, 20)} }
                    span { class: "grow",
                        div { class: "title-s", {t(quality.key())} }
                        div { class: "body-s c2", {t(&format!("{}_desc", quality.key()))} }
                    }
                    if total > 0 {
                        span { class: "label-m c3", {tf("download_estimate", &[&file_size(quality.estimate_bytes(total))])} }
                    }
                }
            }
        }
    }
}

/// The Whisper models: installs, picks and removes them.
#[component]
fn WhisperDialog() -> Element {
    let status = voice::use_whisper()();
    let chosen = whisper::model(&PREFS.read().voice_whisper);
    rsx! {
        Modal { title: t("voice_whisper"),
            div { class: "c2", {t("voice_whisper_message")} }
            for model in &whisper::MODELS {
                {
                    let here = status.installed.contains(&model.id);
                    let percent = status.downloading.filter(|(id, _)| *id == model.id).map(|(_, percent)| percent);
                    let on = here && model == chosen;
                    rsx! {
                        div { key: "{model.id}", class: "whisper",
                            button {
                                class: "opt big grow",
                                disabled: percent.is_some(),
                                "aria-pressed": "{on}",
                                // Picking one that is not here installs it.
                                onclick: move |_| {
                                    app().prefs.edit(|p| p.voice_whisper = model.id.into());
                                    voice::install(model);
                                },
                                span { class: if on { "radio on" } else { "radio" } }
                                span { class: "grow",
                                    div { class: "title-s", "{model.name}" }
                                    div { class: "body-s c2", {t(model.about)} }
                                    div { class: "label-m c3",
                                        if let Some(percent) = percent {
                                            {tf("whisper_downloading", &[&percent])}
                                        } else if here {
                                            {tf("whisper_installed", &[&file_size(model.bytes)])}
                                        } else {
                                            {tf("whisper_missing", &[&file_size(model.bytes)])}
                                        }
                                    }
                                    if let Some(percent) = percent {
                                        div { class: "progress", i { style: "width:{percent}%" } }
                                    }
                                }
                            }
                            if here {
                                button { class: "set-btn danger", "aria-label": tf("whisper_remove_label", &[&model.name]),
                                    onclick: move |_| {
                                        whisper::remove(model);
                                        // Another one that is here takes its place.
                                        if let Some(other) = whisper::status().borrow().installed.first().filter(|_| on) {
                                            app().prefs.edit(|p| p.voice_whisper = other.to_string());
                                        }
                                    },
                                    {t("whisper_remove")}
                                }
                            } else if percent.is_none() {
                                button { class: "set-btn", "aria-label": tf("whisper_install_label", &[&model.name]), onclick: move |_| voice::install(model), {t("whisper_install")} }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What each version brought, latest first.
#[component]
fn NewsDialog() -> Element {
    let versions = use_hook(news::versions);
    use_hook(|| app().prefs.edit(|p| p.news_seen = VERSION.into()));
    rsx! {
        Modal { title: t("news_title"),
            div { class: "news",
                for version in versions {
                    section { key: "{version.version}",
                        div { class: "row g8",
                            h3 { class: "title-l bold", "{version.version}" }
                            if version.version == VERSION { span { class: "news-now", {t("news_installed")} } }
                            span { class: "grow" }
                            span { class: "body-s c3", {text::written_day(&version.date)} }
                        }
                        for group in version.groups {
                            div { class: "news-group", "{t(group.title)}" }
                            ul {
                                for note in group.notes { li { "{note}" } }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ShareDialog(id: i64, name: String) -> Element {
    let (state, _) = use_load("share_error", move || async move { share::share(&app().matching, id).await });
    rsx! {
        Modal { title: tf("share_title", &[&name]),
            div { class: "col g12", style: "align-items:center",
                match state() {
                    Load::Loading => rsx! { div { class: "row g12", {spinner(32)} {t("share_preparing")} } },
                    Load::Failed(e) => rsx! { div { "{e}" } },
                    Load::Ready(shared) => rsx! { SharedCode { shared } },
                }
            }
        }
    }
}

#[component]
fn SharedCode(shared: Shared) -> Element {
    let mut copied = use_signal(|| false);
    let qr = if shared.fits_qr() { shared.qr_svg() } else { None };
    let songs = shared.songs as i64;
    let code = shared.code.clone();
    let message = tf("share_message", &[&shared.name, &shared.code]);
    let offered = shared.code.clone();
    rsx! {
        if let Some(svg) = &qr {
            div { class: "qr", role: "img", "aria-label": t("share_qr"), dangerous_inner_html: "{svg}" }
        }
        div { class: "title-s center", "{shared.name} · {song_count(songs)}" }
        div { class: "body-s c2 center", {t(if qr.is_some() { "share_how" } else { "share_how_no_qr" })} }
        div { class: "code body-s c2 line2", "{shared.code}" }
        if shared.left_out > 0 {
            div { class: "body-s c2 center", {plural("share_left_out", shared.left_out as i64)} }
        }
        if shared.cut > 0 {
            div { class: "body-s c2 center", {plural("share_truncated", songs + shared.left_out as i64)} }
        }
        div { class: "row g8 full",
            Pill { label: t(if copied() { "share_copied" } else { "share_copy" }), class: "grow",
                onclick: move |_| {
                    importer::ignore_copied(&code);
                    copied.set(importer::copy_text(&code));
                },
            }
            Pill { label: t("share_send"), secondary: true, class: "grow",
                onclick: move |_| {
                    importer::ignore_copied(&offered);
                    if importer::copy_text(&message) {
                        toast(t("share_copied"));
                    }
                },
            }
        }
    }
}

/// The queue entries of a list of library songs.
pub fn queue_of<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> Vec<QueueItem> {
    tracks.into_iter().map(QueueItem::from).collect()
}
