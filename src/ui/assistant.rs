//! The assistant's panel: connecting an AI, and the chat, which shows each thing it does.

use dioxus::prelude::*;

use super::icons::*;
use super::kit::*;
use super::state::*;
use crate::ai::chat::{self, Entry};
use crate::ai::tools::Step;
use crate::ai::{keys, logos, url_of, wire, Endpoint, Provider};
use crate::app::app;
use crate::core::strings::{t, tf};
use crate::core::{rt, user_message};

/// Songs a step shows before saying how many more there are.
const SHOWN_SONGS: usize = 5;

/// Keeps the end of the chat in sight, unless the user scrolled up to read. Whether they did is
/// noted as they scroll: once new cards are in, the distance to the end says nothing.
const FOLLOW: &str = "const log = document.querySelector('.ai-log');\
    if (log) {\
        if (!log.onscroll) log.onscroll = () => log.dataset.up = log.scrollHeight - log.scrollTop - log.clientHeight > 60 ? '1' : '';\
        if (!log.dataset.up || log.lastElementChild?.matches('.ai-me')) log.scrollTop = log.scrollHeight;\
    }";

#[component]
pub fn AssistantPanel() -> Element {
    let endpoint = {
        // Drawn again when the choice of model changes.
        let _ = PREFS.read();
        chat::endpoint()
    };
    let mut choosing = use_signal(|| false);
    let setup = choosing() || endpoint.is_none();
    let model = endpoint.as_ref().map(|e| format!("{} · {}", e.provider.label(), e.model));
    rsx! {
        aside { class: "side assistant", "aria-label": t("ai_title"),
            div { class: "side-head",
                div { class: "ai-orb", {icon(F_AUTO_AWESOME, 18)} }
                div { class: "grow",
                    h2 { class: "title-m bold line1", {t("ai_title")} }
                    if let Some(model) = model.filter(|_| !setup) { div { class: "label-s c2 line1", title: "{model}", "{model}" } }
                }
                if !setup {
                    IconBtn { shape: O_EDIT, label: t("ai_new_chat"), size: 18, class: "icon-btn small", onclick: move |_| app().assistant.reset() }
                    IconBtn { shape: O_SETTINGS, label: t("ai_settings"), size: 18, class: "icon-btn small", onclick: move |_| choosing.set(true) }
                }
                IconBtn { shape: F_CLOSE, label: t("action_close"), size: 20, class: "icon-btn small", onclick: move |_| toggle_panel(Panel::Assistant) }
            }
            if setup {
                Setup { back: endpoint.is_some(), done: move |_| choosing.set(false) }
            } else {
                Conversation {}
            }
        }
    }
}

// Connecting

#[component]
fn Setup(back: bool, done: EventHandler<()>) -> Element {
    let mut picked = use_signal(|| None::<Provider>);
    rsx! {
        div { class: "side-body ai-setup",
            if let Some(provider) = picked() {
                Connect { key: "{provider.id()}", provider, back: move |_| picked.set(None), done }
            } else {
                if back { button { class: "ai-back", onclick: move |_| done.call(()), {icon(O_ARROW_BACK, 16)} {t("ai_back")} } }
                div { class: "ai-hero",
                    div { class: "ai-orb big", {icon(F_AUTO_AWESOME, 30)} }
                    div { class: "headline-s bold", {t("ai_setup_title")} }
                    div { class: "body-m c2", {t("ai_setup_text")} }
                }
                for local in [false, true] {
                    h3 { class: "ai-group", {t(if local { "ai_local" } else { "ai_cloud" })} }
                    div { class: "ai-providers",
                        for provider in Provider::ALL.into_iter().filter(|p| p.local() == local) {
                            button { key: "{provider.id()}", class: if PREFS.read().ai_provider == provider.id() { "ai-provider on" } else { "ai-provider" },
                                onclick: move |_| picked.set(Some(provider)),
                                span { class: "ai-mark",
                                    if let Some(mark) = logos::path(provider) {
                                        svg { view_box: "0 0 24 24", width: "16", height: "16", fill: "currentColor", "aria-hidden": "true", path { d: mark } }
                                    } else {
                                        {provider.label()[..1].to_string()}
                                    }
                                }
                                span { class: "grow line2", {provider.label()} }
                            }
                        }
                    }
                }
                div { class: "body-s c2 ai-note", {icon(O_LOCK, 14)} span { {t("ai_privacy")} } }
            }
        }
    }
}

#[component]
fn Connect(provider: Provider, back: EventHandler<()>, done: EventHandler<()>) -> Element {
    let saved = use_hook(|| keys::get(provider).is_some());
    let mut key = use_signal(String::new);
    let url = use_signal(|| url_of(provider, app().prefs.get().ai_urls.get(provider.id())));
    let filter = use_signal(String::new);
    let mut models = use_signal(|| None::<Load<Vec<String>>>);
    let connect = use_callback(move |()| {
        let typed = key.peek().trim().to_string();
        let endpoint = Endpoint {
            provider,
            url: url_of(provider, Some(&url.peek())),
            key: Some(typed.clone()).filter(|k| !k.is_empty()).or_else(|| keys::get(provider)),
            model: String::new(),
        };
        models.set(Some(Load::Loading));
        spawn(async move {
            let address = endpoint.url.clone();
            let listed = rt::run(async move { wire::models(&endpoint).await }).await;
            models.set(Some(match listed {
                // Kept only once the service accepted them.
                Ok(found) => {
                    if !typed.is_empty() {
                        if let Err(e) = keys::set(provider, &typed) {
                            log::warn!("could not save the key: {e}");
                        }
                    }
                    if provider.local() {
                        app().prefs.edit(|p| drop(p.ai_urls.insert(provider.id().into(), address)));
                    }
                    Load::Ready(found)
                }
                Err(e) => Load::Failed(user_message(&e, "ai_error_stream")),
            }));
        });
    });
    // With nothing to type, it connects at once.
    use_hook(move || {
        if saved || provider.local() {
            connect.call(());
        }
    });
    let choose = move |model: String| {
        app().prefs.edit(|p| {
            p.ai_provider = provider.id().into();
            p.ai_models.insert(provider.id().into(), model);
        });
        done.call(());
    };
    let needs_key = !provider.local() && !saved && key.read().trim().is_empty();
    let chosen = PREFS.read().ai_models.get(provider.id()).cloned();
    rsx! {
        button { class: "ai-back", onclick: move |_| back.call(()), {icon(O_ARROW_BACK, 16)} {t("ai_back")} }
        div { class: "headline-s bold", {provider.label()} }
        if provider.local() {
            label { class: "ai-label", {t("ai_url")}
                input { class: "ai-input", value: "{url}", spellcheck: "false", oninput: { let mut url = url; move |e: FormEvent| url.set(e.value()) } }
            }
        }
        label { class: "ai-label", {t(if provider.local() { "ai_key_optional" } else { "ai_key" })}
            input { class: "ai-input", r#type: "password", value: "{key}", spellcheck: "false", autocomplete: "off",
                placeholder: if saved { t("ai_key_saved") } else { String::new() },
                oninput: move |e| key.set(e.value()),
                onkeydown: move |e| if e.key() == Key::Enter && !needs_key { connect.call(()) },
            }
        }
        div { class: "row g8", style: "flex-wrap:wrap",
            Pill { label: t("ai_connect"), disabled: needs_key, onclick: move |_| connect.call(()) }
            TextBtn { label: t(if provider.local() { "ai_get_app" } else { "ai_get_key" }), class: "c2", onclick: move |_| open_outside(provider.help_url()) }
            if saved {
                TextBtn { label: t("ai_forget"), class: "c2", onclick: move |_| {
                    if let Err(e) = keys::set(provider, "") {
                        log::warn!("could not forget the key: {e}");
                    }
                    back.call(());
                } }
            }
        }
        match models() {
            None => rsx! {},
            Some(Load::Loading) => rsx! { div { class: "row g8 c2 body-m", {spinner(16)} {t("ai_connecting")} } },
            Some(Load::Failed(why)) => rsx! { div { class: "ai-error", "{why}" } },
            Some(Load::Ready(found)) => {
                let wanted = filter.read().to_lowercase();
                let shown: Vec<String> = found.iter().filter(|m| m.to_lowercase().contains(&wanted)).cloned().collect();
                rsx! {
                    h3 { class: "ai-group", {t("ai_model")} }
                    if found.is_empty() {
                        div { class: "body-m c2", {t("ai_no_models")} }
                    } else {
                        div { class: "body-s c2", {t("ai_model_hint")} }
                        if found.len() > 8 { FilterField { value: filter, placeholder: t("ai_model_filter") } }
                        div { class: "ai-models",
                            for model in shown {
                                button { key: "{model}", class: if chosen.as_ref() == Some(&model) { "ai-model on" } else { "ai-model" },
                                    onclick: { let model = model.clone(); move |_| choose(model.clone()) },
                                    "{model}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// The chat

#[component]
fn Conversation() -> Element {
    let mut draft = use_signal(String::new);
    let talk = CHAT.read();
    let busy = talk.busy;
    use_effect(|| {
        let _ = CHAT.read();
        document::eval(FOLLOW);
    });
    let mut send = move |text: String| {
        if !CHAT.peek().busy && !text.trim().is_empty() {
            app().assistant.send(text);
            draft.set(String::new());
        }
    };
    // Waiting for the model: nothing of its reply is on screen yet.
    let thinking = busy && !matches!(talk.entries.last(), Some(Entry::Reply(_)) | Some(Entry::Step(Step { done: false, .. })));
    rsx! {
        div { class: "side-body ai-log", role: "log", "aria-live": "polite",
            if talk.entries.is_empty() {
                div { class: "ai-hero",
                    div { class: "ai-orb big", {icon(F_AUTO_AWESOME, 30)} }
                    div { class: "headline-s bold", {t("ai_hello")} }
                    div { class: "body-m c2", {t("ai_hello_text")} }
                }
                div { class: "ai-tries",
                    for key in ["ai_try_1", "ai_try_2", "ai_try_3", "ai_try_4"] {
                        button { key: "{key}", class: "ai-try", onclick: move |_| send(t(key)), {t(key)} }
                    }
                }
            }
            for (i, entry) in talk.entries.iter().enumerate() {
                match entry {
                    Entry::User(text) => rsx! { div { key: "{i}", class: "ai-me plain", "{text}" } },
                    Entry::Reply(text) => rsx! { div { key: "{i}", class: "ai-reply plain", {markdown(text)} } },
                    Entry::Step(step) => rsx! { StepCard { key: "{i}", index: i, step: step.clone() } },
                    Entry::Error(why) => rsx! { div { key: "{i}", class: "ai-error plain", "{why}" } },
                }
            }
            if thinking {
                div { class: "ai-dots", "aria-label": t("ai_thinking"), span {} span {} span {} }
                div { class: "ai-slow body-s c2", {t("ai_slow")} }
            }
        }
        div { class: "ai-compose",
            textarea { class: "ai-field", rows: "1", value: "{draft}", placeholder: t("ai_placeholder"), "aria-label": t("ai_placeholder"),
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                oninput: move |e| draft.set(e.value()),
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Enter && !e.modifiers().shift() {
                        e.prevent_default();
                        let text = draft.peek().clone();
                        send(text);
                    }
                },
            }
            if busy {
                IconBtn { shape: F_STOP, label: t("ai_stop"), size: 18, class: "ai-send", onclick: move |_| app().assistant.stop() }
            } else {
                IconBtn { shape: O_ARROW_UPWARD, label: t("ai_send"), size: 20, class: "ai-send", disabled: draft.read().trim().is_empty(), onclick: move |_| { let text = draft.peek().clone(); send(text); } }
            }
        }
    }
}

fn step_icon(tool: &str) -> &'static str {
    match tool {
        "search_songs" => O_SEARCH,
        "play" => F_PLAY_ARROW,
        "add_to_queue" => O_QUEUE_MUSIC,
        "player_control" => F_VOLUME_UP,
        "get_state" => F_GRAPHIC_EQ,
        "get_taste" => F_PERSON,
        "create_playlist" => O_PLAYLIST_ADD,
        "edit_playlist" => O_EDIT,
        _ => O_LIBRARY_MUSIC,
    }
}

#[component]
fn StepCard(index: usize, step: Step) -> Element {
    let more = step.songs.len().saturating_sub(SHOWN_SONGS);
    rsx! {
        div { class: if step.failed { "ai-step failed" } else if step.done { "ai-step" } else { "ai-step running" },
            div { class: "row g8",
                span { class: "ai-step-icon", {icon(step_icon(&step.tool), 16)} }
                span { class: "grow title-s line2", "{step.title}" }
                if !step.done {
                    {spinner(14)}
                } else {
                    span { class: "ai-step-state", {icon(if step.failed { O_CLOSE } else { O_CHECK }, 16)} }
                }
            }
            if let Some(detail) = &step.detail { div { class: "body-s c2 line2", title: "{detail}", "{detail}" } }
            if !step.songs.is_empty() {
                div { class: "col g6",
                    for (i, song) in step.songs.iter().take(SHOWN_SONGS).enumerate() {
                        div { key: "{i}", class: "row g8",
                            Art { seed: song.artist.clone(), label: song.title.clone(), url: song.artwork.clone(), size: 32, radius: 4 }
                            div { class: "grow",
                                div { class: "body-s line1", "{song.title}" }
                                div { class: "body-s c2 line1", "{song.artist}" }
                            }
                        }
                    }
                    if more > 0 { div { class: "body-s c2", {tf("ai_more", &[&more])} } }
                }
            }
            if step.done && (step.playlist.is_some() || step.removed.is_some()) {
                div { class: "row g8",
                    if let Some((id, _)) = step.playlist.clone() {
                        button { class: "ai-chip", onclick: move |_| open(Route::Playlist(id)), {t("ai_open_playlist")} }
                    }
                    if step.removed.is_some() {
                        button { class: "ai-chip", onclick: move |_| {
                            if let Some(removed) = app().assistant.take_removed(index) {
                                change(app().library.restore(&removed));
                            }
                        }, {t("action_undo")} }
                    }
                }
            }
        }
    }
}

/// A line of a reply: its pieces, each bold or not.
fn pieces(line: &str) -> Vec<(bool, String)> {
    line.split("**").enumerate().filter(|(_, s)| !s.is_empty()).map(|(i, s)| (i % 2 == 1, s.to_string())).collect()
}

/// The little of Markdown that chat replies use: paragraphs, lists, headings and bold.
fn markdown(text: &str) -> Element {
    let lines = text.lines().filter(|l| !l.trim().is_empty()).map(|line| {
        let line = line.trim();
        let title = line.starts_with('#');
        let item = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
        let class = if title { "ai-h" } else if item.is_some() { "ai-li" } else { "" };
        (class, pieces(item.unwrap_or_else(|| line.trim_start_matches('#').trim_start())))
    });
    rsx! {
        for (i, (class, parts)) in lines.enumerate() {
            p { key: "{i}", class,
                for (j, (bold, piece)) in parts.into_iter().enumerate() {
                    if bold { strong { key: "{j}", "{piece}" } } else { span { key: "{j}", "{piece}" } }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_is_what_is_between_stars() {
        assert_eq!(pieces("a **b** c"), [(false, "a ".into()), (true, "b".into()), (false, " c".into())]);
        assert_eq!(pieces("**b**"), [(true, "b".to_string())]);
    }
}
