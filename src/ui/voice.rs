//! Plays the song asked for aloud: the shortcut listens once, and the song plays.

use dioxus::prelude::*;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::Arc;

use super::state::*;
use crate::app::app;
use crate::core::strings::{t, tf};
use crate::core::{rt, user_error, user_message};
use crate::data::youtube;
use crate::model::{RemoteSong, SearchKind};
use crate::player::queue::QueueItem;
use crate::voice::mic::{self, Heard};
use crate::voice::notice::Notice;
use crate::voice::song;
use crate::voice::whisper::{self, Status};

const IDLE: u8 = 0;
const LISTENING: u8 = 1;
/// Asked to stop listening and go on with what was said.
const ENOUGH: u8 = 2;
const WORKING: u8 = 3;
static STAGE: AtomicU8 = AtomicU8::new(IDLE);

/// Songs looked at of each search.
const MAX_FOUND: usize = 6;

/// The Whisper models here and the download going on, as they change.
pub fn use_whisper() -> Signal<Status> {
    let mut status = use_signal(|| whisper::status().borrow().clone());
    use_future(move || async move {
        let mut changes = whisper::status();
        loop {
            let now = changes.borrow_and_update().clone();
            status.set(now);
            if changes.changed().await.is_err() {
                return;
            }
        }
    });
    status
}

/// Downloads a Whisper model, which goes on whatever the screens do.
pub fn install(model: &'static whisper::Model) {
    dioxus::core::spawn_forever(async move {
        if let Err(e) = rt::run(whisper::install(model)).await {
            toast(user_message(&e, "voice_error_download"));
        }
    });
}

/// The shortcut: listens, or stops listening when it already is.
pub fn press() {
    let moved = |from, to| STAGE.compare_exchange(from, to, Relaxed, Relaxed).is_ok();
    if moved(LISTENING, ENOUGH) || !moved(IDLE, LISTENING) {
        return;
    }
    dioxus::core::spawn_forever(async {
        let notice = Arc::new(Notice::listening(t("voice_listening")));
        let interrupted = PLAYBACK.peek().is_playing();
        let outcome = request(notice.clone()).await;
        match outcome {
            Ok(text) => notice.end(text, true),
            Err(e) => {
                log::warn!("voice request failed: {e:#}");
                if interrupted {
                    app().player.resume();
                }
                notice.end(user_message(&e, "search_nothing_found"), false);
            }
        }
        STAGE.store(IDLE, Relaxed);
    });
}

/// Listens and plays the song asked for; what the notice says then.
async fn request(notice: Arc<Notice>) -> anyhow::Result<String> {
    let hearer = whisper::model(&app().prefs.get().voice_whisper);
    if !whisper::is_installed(hearer) {
        // Not listening yet, so the shortcut does nothing meanwhile.
        STAGE.store(WORKING, Relaxed);
        let shown = notice.clone();
        let tell = move |percent: u8| shown.progress(tf("voice_downloading", &[&hearer.name, &percent]), percent);
        tell(0);
        rt::run(whisper::install_telling(hearer, tell)).await?;
        notice.listen(t("voice_listening"));
        STAGE.store(LISTENING, Relaxed);
    }
    // The music would be heard as part of the request.
    app().player.pause();
    let shown = notice.clone();
    let heard = rt::run(async move {
        tokio::task::spawn_blocking(move || mic::record(|| STAGE.load(Relaxed) == ENOUGH, |level| shown.level(level))).await
    })
    .await;
    STAGE.store(WORKING, Relaxed);
    let sound = match heard? {
        Heard::Speech(sound) => sound,
        Heard::Nothing => return Err(user_error("voice_error_silence")),
        Heard::NoMicrophone => return Err(user_error("voice_error_mic")),
    };
    notice.working(t("voice_working"));
    let said = rt::run(async move {
        let library = &app().library;
        // Likely to be said, and spelled right only when Whisper knows them.
        let mut names = library.main_artists(15).unwrap_or_default();
        names.extend(library.playlists().unwrap_or_default().into_iter().map(|p| p.name).take(10));
        tokio::task::spawn_blocking(move || whisper::transcribe(hearer, &sound, &names)).await?
    })
    .await?;
    if said.is_empty() {
        return Err(user_error("voice_error_silence"));
    }
    // Shown, so that it is clear when it was misheard.
    notice.working(format!("“{said}”"));
    let item = rt::run(async move { find(&said).await }).await?;
    let name = format!("{} · {}", item.title, item.artist);
    app().player.play(vec![item], 0, Some("search".into()), None);
    Ok(tf("voice_playing", &[&name]))
}

async fn find(said: &str) -> anyhow::Result<QueueItem> {
    let songs = search(said).await?;
    let place = song::meant(said, &songs).ok_or_else(|| user_error("search_nothing_found"))?;
    Ok(app().radio.queue_item(&songs[place], false))
}

async fn search(said: &str) -> anyhow::Result<Vec<RemoteSong>> {
    let (whole, rest) = song::searches(said);
    let first = |query: String| async move {
        let mut songs = if query.is_empty() { Vec::new() } else { youtube::search(&query, SearchKind::Songs).await? };
        songs.truncate(MAX_FOUND);
        Ok::<_, anyhow::Error>(songs)
    };
    let (mut songs, more) = tokio::try_join!(first(whole), first(rest))?;
    songs.extend(more);
    Ok(songs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each of the requests in `MUTEIFY_SAID` would play, parted by "|".
    #[test]
    #[ignore]
    fn live_finds_songs() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for said in std::env::var("MUTEIFY_SAID").expect("requests").split('|') {
            let started = std::time::Instant::now();
            let songs = runtime.block_on(search(said)).unwrap();
            let found = song::meant(said, &songs).map(|i| format!("{} / {}", songs[i].title, songs[i].artist_line()));
            println!("{} ms {said} => {found:?}", started.elapsed().as_millis());
        }
    }
}
