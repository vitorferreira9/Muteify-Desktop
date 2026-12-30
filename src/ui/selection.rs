//! Songs picked in a list with Ctrl or Shift, and what is done with all of them at once.

use dioxus::prelude::*;

use super::icons::*;
use super::kit::*;
use super::overlays::PlaylistPicker;
use super::state::*;
use crate::app::app;
use crate::core::strings::{plural, t, tf};
use crate::player::queue::QueueItem;

/// A picked line of a list.
#[derive(Clone, Copy, Debug)]
pub struct Pick {
    pub track: i64,
    /// Its place in the playlist, which tells repeated songs apart.
    pub place: usize,
    pub playable: bool,
    /// Can be taken out of the list it is in.
    pub removable: bool,
}

/// The same line, even if what can be done with it changed: a song is still being looked up
/// when it is picked, and playable a moment later.
impl PartialEq for Pick {
    fn eq(&self, other: &Self) -> bool {
        (self.track, self.place) == (other.track, other.place)
    }
}

#[derive(Clone, PartialEq, Default)]
pub struct Selection {
    /// The list, as the queue names it: "playlist:3", "liked" or "album:2".
    pub source: String,
    /// In the order the list shows them.
    pub picked: Vec<Pick>,
    anchor: Option<Pick>,
}

pub static SELECTION: GlobalSignal<Selection> = Signal::global(Selection::default);

pub fn is_picked(source: &str, pick: Pick) -> bool {
    let selection = SELECTION.read();
    selection.source == source && selection.picked.contains(&pick)
}

/// Lets go of every song; false when there was none.
pub fn clear() -> bool {
    let any = !SELECTION.peek().picked.is_empty();
    if any {
        *SELECTION.write() = Selection::default();
    }
    any
}

/// A click on a line of `order`, the list as it is on screen.
pub fn click(source: &str, order: &[Pick], at: usize, keys: Modifiers) {
    let Some(&clicked) = order.get(at) else { return };
    let mut selection = SELECTION.peek().clone();
    if selection.source != source {
        selection = Selection { source: source.to_string(), ..Default::default() };
    }
    (selection.picked, selection.anchor) =
        picked(order, &selection.picked, selection.anchor, clicked, keys.ctrl() || keys.meta(), keys.shift());
    *SELECTION.write() = selection;
}

/// What is picked after a click, and where the next Shift starts from.
fn picked(order: &[Pick], before: &[Pick], anchor: Option<Pick>, clicked: Pick, ctrl: bool, shift: bool) -> (Vec<Pick>, Option<Pick>) {
    let place = |pick: Pick| order.iter().position(|p| *p == pick);
    let range = anchor.filter(|_| shift).and_then(place).zip(place(clicked));
    let wanted = |p: &Pick| match range {
        Some((from, to)) => {
            let inside = place(*p).is_some_and(|i| i >= from.min(to) && i <= from.max(to));
            inside || (ctrl && before.contains(p))
        }
        None if ctrl => before.contains(p) != (*p == clicked),
        None => *p == clicked,
    };
    let next = order.iter().copied().filter(wanted).collect();
    (next, if range.is_some() { anchor } else { Some(clicked) })
}

fn tracks(picks: &[Pick]) -> Vec<i64> {
    picks.iter().map(|p| p.track).collect()
}

/// The songs that have something to play, as the queue takes them.
fn playable(picks: &[Pick]) -> Vec<QueueItem> {
    let library = &app().library;
    picks.iter().filter(|p| p.playable).filter_map(|p| library.track(p.track).ok().flatten()).map(|t| QueueItem::from(&t)).collect()
}

fn enqueue(picks: &[Pick], next: bool) {
    close();
    let mut items = playable(picks);
    if items.is_empty() {
        return;
    }
    let player = &app().player;
    if PLAYBACK.peek().current().is_none() {
        player.play(items, 0, None, None);
    } else {
        // Each one that "plays next" goes in front of the one before it.
        if next {
            items.reverse();
        }
        for item in items {
            player.enqueue(item, next);
        }
    }
    toast(t(if next { "toast_play_next" } else { "toast_added_to_queue" }));
}

/// Takes the picked songs out of their playlist or out of the liked songs, with a way back.
pub fn remove() {
    let selection = SELECTION.peek().clone();
    let picks: Vec<Pick> = selection.picked.iter().filter(|p| p.removable).copied().collect();
    if picks.is_empty() {
        return;
    }
    close();
    let done = if selection.source == "liked" {
        app().library.unlike(&tracks(&picks))
    } else if let Some(Ok(playlist)) = selection.source.strip_prefix("playlist:").map(str::parse) {
        app().library.remove_songs(playlist, &picks.iter().map(|p| p.place).collect::<Vec<_>>())
    } else {
        return;
    };
    clear();
    match done {
        Ok(deleted) => offer_undo(plural("undo_songs_removed", picks.len() as i64), deleted),
        Err(e) => log::error!("could not save: {e}"),
    }
}

#[component]
pub fn SelectionMenu() -> Element {
    let selection = SELECTION();
    let picks = selection.picked.clone();
    let liked = selection.source == "liked";
    let ids = tracks(&picks);
    let (next, last, like, add) = (picks.clone(), picks.clone(), ids.clone(), ids.clone());
    rsx! {
        Menu {
            {menu_title(plural("selected_count", picks.len() as i64))}
            if picks.iter().any(|p| p.playable) {
                MenuOption { label: t("play_next"), shape: O_PLAYLIST_PLAY, onclick: move |_| enqueue(&next, true) }
                MenuOption { label: t("add_to_queue"), shape: O_QUEUE_MUSIC, onclick: move |_| enqueue(&last, false) }
            }
            if !liked {
                MenuOption { label: t("favorite_add"), shape: O_FAVORITE_BORDER,
                    onclick: move |_| {
                        close();
                        change(app().library.like(&like));
                        toast(t("toast_liked"));
                    },
                }
            }
            SubMenu { label: t("add_to_playlist"), shape: O_PLAYLIST_ADD,
                PlaylistPicker {
                    new: Overlay::NewPlaylistForMany(ids),
                    choose: move |(playlist, name): (i64, String)| {
                        close();
                        change(app().library.add_all_to_playlist(playlist, &add));
                        toast(tf("search_added_to", &[&name]));
                    },
                }
            }
            if picks.iter().any(|p| p.removable) {
                div { class: "menu-divider" }
                MenuOption { label: t(if liked { "favorite_remove" } else { "remove_from_playlist" }), shape: O_REMOVE_CIRCLE_OUTLINE, danger: true,
                    onclick: move |_| remove(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_toggles_and_shift_takes_the_range() {
        let order: Vec<Pick> = (0..5).map(|i| Pick { track: i as i64, place: i, playable: true, removable: true }).collect();
        let ids = |picks: &[Pick]| picks.iter().map(|p| p.track).collect::<Vec<_>>();
        let (one, anchor) = picked(&order, &[], None, order[1], false, false);
        assert_eq!(ids(&one), [1]);
        let (two, anchor) = picked(&order, &one, anchor, order[3], true, false);
        assert_eq!(ids(&two), [1, 3]);
        let (range, kept) = picked(&order, &two, anchor, order[0], false, true);
        assert_eq!(ids(&range), [0, 1, 2, 3]);
        assert_eq!(kept, anchor);
        let (less, _) = picked(&order, &range, kept, order[2], true, false);
        assert_eq!(ids(&less), [0, 1, 3]);
        let (only, _) = picked(&order, &less, kept, order[4], false, false);
        assert_eq!(ids(&only), [4]);
    }
}
