//! The jam's screens: starting one with a playlist, joining one, and who is in it.

use dioxus::prelude::*;

use super::icons::*;
use super::kit::*;
use super::state::*;
use super::{importer, library, playlist};
use crate::app::app;
use crate::core::strings::{t, tf};
use crate::core::text::song_count;
use crate::jam::{wire, State};

/// What a new jam plays.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    /// The queue, going on from where it is.
    Queue,
    Liked,
    Playlist(i64),
}

/// Starts a jam, and its music with it.
pub fn start(source: Source) {
    // First: as a guest, only leaving the other jam gives the player back.
    app().jam.host();
    let player = &app().player;
    let from = match source {
        Source::Queue => None,
        Source::Liked => Some("liked".to_string()),
        Source::Playlist(id) => Some(playlist::source(id)),
    };
    // Already what plays: starting it again would pause it.
    if from.is_none_or(|from| player.state().is_from(&from)) {
        player.resume();
    } else {
        match source {
            Source::Playlist(id) => playlist::start(id),
            _ => library::play_liked(),
        }
    }
    show(Overlay::Jam);
}

/// Joins the jam of an invite, showing how it goes.
pub fn join(code: &str) {
    app().jam.join(code);
    show(Overlay::Jam);
}

/// Says who came and went, why a jam is over, and what a guest cannot do.
pub fn use_notices() {
    let mut before = use_hook(|| CopyValue::new(JAM.peek().clone()));
    use_effect(move || {
        let now = JAM();
        let last = before.replace(now.clone());
        if let State::Ended(why) = now {
            if last.is_on() {
                toast(t(why));
            }
            return;
        }
        if !(last.is_on() && now.is_on()) {
            return;
        }
        let (old, new) = (last.people(), now.people());
        if let Some(name) = missing(old, new) {
            toast(tf("jam_someone_joined", &[&name]));
        } else if let Some(name) = missing(new, old) {
            toast(tf("jam_someone_left", &[&name]));
        }
    });
    let refused = use_memo(|| PLAYBACK.read().refused);
    let mut said = use_hook(|| CopyValue::new(*refused.peek()));
    use_effect(move || {
        let count = refused();
        if said.replace(count) != count {
            toast(t("jam_only_host"));
        }
    });
}

/// Someone in `there` more times than in `here`: two people may have the same name.
fn missing(here: &[String], there: &[String]) -> Option<String> {
    let count = |list: &[String], name: &String| list.iter().filter(|n| *n == name).count();
    there.iter().find(|name| count(there, name) > count(here, name)).cloned()
}

#[component]
pub fn JamButton() -> Element {
    let jam = JAM.read();
    let on = jam.is_on();
    let count = jam.people().len();
    let label = if on { tf("jam_in_with", &[&count]) } else { t("jam") };
    rsx! {
        button { class: if on { "ghost on" } else { "ghost" }, "aria-label": "{label}", title: "{label}", onclick: move |_| show(Overlay::Jam),
            {icon(F_GROUP, 20)}
            if on { span { "{count}" } }
        }
    }
}

#[component]
pub fn JamDialog() -> Element {
    let jam = JAM();
    rsx! {
        Modal { title: t("jam"),
            div { class: "col g12 jam",
                match jam {
                    State::Out => rsx! { Enter { why: None } },
                    State::Ended(why) => rsx! { Enter { why } },
                    State::Starting => rsx! { Waiting { text: t("jam_starting") } },
                    State::Joining => rsx! { Waiting { text: t("jam_joining") } },
                    State::Hosting { code, people } => rsx! {
                        Invite { code }
                        People { people }
                        Pill { label: t("jam_end"), secondary: true, onclick: move |_| app().jam.leave() }
                    },
                    State::Guest { people, live } => rsx! {
                        if !live { div { class: "row g12 c2", {spinner(20)} {t("jam_reconnecting")} } }
                        div { class: "body-s c2", {tf("jam_guest_how", &[&people.first().cloned().unwrap_or_else(|| t("jam_someone"))])} }
                        People { people }
                        Pill { label: t("jam_leave"), secondary: true, onclick: move |_| app().jam.leave() }
                    },
                }
            }
        }
    }
}

#[component]
fn Waiting(text: String) -> Element {
    rsx! {
        div { class: "row g12", {spinner(24)} "{text}" }
        Pill { label: t("action_cancel"), secondary: true, onclick: move |_| app().jam.leave() }
    }
}

#[component]
fn Enter(why: Option<&'static str>) -> Element {
    let code = use_signal(String::new);
    let mut wrong = use_signal(|| false);
    let enter = move |()| match wire::find_invite(&code.peek()) {
        Some(invite) => join(invite),
        None => wrong.set(true),
    };
    let error = if wrong() { Some("jam_error_invite") } else { why };
    rsx! {
        div { class: "c2", {t("jam_about")} }
        Pill { label: t("jam_new"), onclick: move |_| show(Overlay::StartJam) }
        div { class: "title-s", style: "margin-top:8px", {t("jam_or_join")} }
        div { class: "row g8",
            div { class: "grow", TextField { value: code, placeholder: t("jam_invite_hint"), onenter: enter } }
            Pill { label: t("jam_join"), secondary: true, disabled: code.read().trim().is_empty(), onclick: enter }
        }
        if let Some(error) = error { div { class: "body-s err", role: "alert", {t(error)} } }
    }
}

#[component]
fn Invite(code: String) -> Element {
    let mut copied = use_signal(|| false);
    rsx! {
        div { class: "body-s c2", {t("jam_how")} }
        Pill { label: t(if copied() { "share_copied" } else { "jam_invite" }),
            onclick: move |_| {
                importer::ignore_copied(&code);
                copied.set(importer::copy_text(&tf("jam_message", &[&code])));
            },
        }
        div { class: "body-s c3", {t("jam_privacy")} }
    }
}

#[component]
fn People(people: Vec<String>) -> Element {
    rsx! {
        div { class: "title-s", style: "margin-top:4px", {t("jam_people")} }
        div { class: "col scroll g8 jam-people",
            for (i, name) in people.into_iter().enumerate() {
                div { key: "{i}", class: "row g12",
                    Avatar { name: name.clone(), size: 32 }
                    span { class: "grow line1", "{name}" }
                    if i == 0 { span { class: "body-s c2", {t("jam_host")} } }
                }
            }
        }
    }
}

/// Which music a new jam plays: a playlist, the liked songs or what is already playing.
#[component]
pub fn StartJam() -> Element {
    let playlists = use_db(|| app().library.playlists());
    let liked = use_db(|| Ok(app().library.favorites()?.len() as i64));
    // A guest's queue is the jam's, and goes away with it.
    let playing = PLAYBACK.read().current().filter(|_| !matches!(&*JAM.read(), State::Guest { .. })).map(|c| c.title.clone());
    let mut picked = use_signal(|| None::<Source>);
    let mut options: Vec<(Source, String, String)> = Vec::new();
    if let Some(title) = playing {
        options.push((Source::Queue, t("jam_keep_queue"), title));
    }
    if liked() > 0 {
        options.push((Source::Liked, t("liked_songs"), song_count(liked())));
    }
    options.extend(playlists().into_iter().filter(|p| p.track_count > 0).map(|p| (Source::Playlist(p.id), p.name, song_count(p.track_count))));
    rsx! {
        Dialog {
            title: t("jam_choose"),
            actions: rsx! {
                {cancel_button()}
                TextBtn { label: t("jam_start"), disabled: picked().is_none(),
                    onclick: move |_| {
                        if let Some(source) = picked() {
                            start(source);
                        }
                    },
                }
            },
            if options.is_empty() { div { class: "c2", {t("jam_nothing")} } }
            div { class: "scroll", role: "radiogroup",
                for (i, (source, name, about)) in options.into_iter().enumerate() {
                    button { key: "{i}", class: "pick", role: "radio", "aria-checked": "{picked() == Some(source)}",
                        onclick: move |_| picked.set(Some(source)),
                        ondoubleclick: move |_| start(source),
                        span { class: if picked() == Some(source) { "radio on" } else { "radio" } }
                        span { class: "grow", style: "min-width:0",
                            div { class: "body-l line1", "{name}" }
                            div { class: "body-s c2 line1", "{about}" }
                        }
                    }
                }
            }
        }
    }
}
