//! Everything the screens use, built once at start.

use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::mpsc;

use crate::ai::chat::Assistant;
use crate::core::db::Db;
use crate::core::prefs::PrefsStore;
use crate::core::{data_dir, strings};
use crate::data::covers::Covers;
use crate::data::details::Details;
use crate::data::downloads::Downloads;
use crate::data::explore::Explore;
use crate::data::library::Library;
use crate::data::lyrics::LyricsStore;
use crate::data::matching::Matching;
use crate::data::radio::Radio;
use crate::data::sync::Sync;
use crate::data::updater::Updater;
use crate::jam::Jam;
use crate::player::controller::{Command, Player};
use crate::server;

pub struct App {
    pub db: Arc<Db>,
    pub prefs: Arc<PrefsStore>,
    pub library: Library,
    pub matching: Arc<Matching>,
    pub sync: Arc<Sync>,
    pub radio: Arc<Radio>,
    pub lyrics: LyricsStore,
    pub explore: Explore,
    pub covers: Arc<Covers>,
    pub details: Arc<Details>,
    pub downloads: Arc<Downloads>,
    pub player: Arc<Player>,
    pub jam: Arc<Jam>,
    pub assistant: Arc<Assistant>,
    pub updater: Arc<Updater>,
    /// Address of the local server, secret included.
    pub server: String,
    /// What the player asks of the web view; taken once, by the window.
    pub commands: Mutex<Option<mpsc::UnboundedReceiver<Command>>>,
    /// Links handed over by other starts of the app; taken once, by the window.
    pub links: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
}

static APP: OnceLock<App> = OnceLock::new();

pub fn app() -> &'static App {
    APP.get().expect("the app is built before the window")
}

/// `link` is the one the app was opened with, if any.
pub fn build(links: mpsc::UnboundedReceiver<String>, link: Option<String>) -> anyhow::Result<()> {
    let dir = data_dir();
    let links = first(link, links);
    std::fs::create_dir_all(&dir)?;
    let prefs = Arc::new(PrefsStore::open(dir.join("settings.json")));
    strings::set_language(strings::Language::from_tag(&prefs.get().language));
    let db = Arc::new(Db::open(&dir.join("library.db"))?);
    let library = Library::new(db.clone());
    let matching = Matching::new(library.clone());
    let radio = Radio::new(matching.clone());
    let covers = Arc::new(Covers::new(dir.join("covers"), dir.join("playlist-covers")));
    match library.own_covers() {
        Ok(used) => covers.sweep_own(&used),
        Err(e) => log::warn!("could not read the playlists' covers: {e}"),
    }
    let downloads = Downloads::new(db.clone(), prefs.clone(), matching.clone(), dir.join("downloads"));
    downloads.start();
    let (player, commands) = Player::new(matching.clone(), radio.clone(), downloads.clone(), prefs.clone(), dir.clone());
    crate::player::discord::start(player.clone(), prefs.clone());
    let app = App {
        server: server::start(downloads.clone(), covers.clone())?,
        sync: Sync::new(matching.clone()),
        lyrics: LyricsStore::new(dir.join("lyrics")),
        explore: Explore::new(library.clone(), dir.join("genre-covers.json")),
        details: Details::new(library.clone()),
        jam: Jam::new(player.clone(), matching.clone(), prefs.clone()),
        assistant: Assistant::new(),
        updater: Updater::new(prefs.clone(), dir.join("updates")),
        db,
        prefs,
        library,
        matching,
        radio,
        covers,
        downloads,
        player,
        commands: Mutex::new(Some(commands)),
        links: Mutex::new(Some(links)),
    };
    APP.set(app).map_err(|_| anyhow::anyhow!("built twice"))
}

/// `links` with `link` ahead of them.
fn first(link: Option<String>, mut links: mpsc::UnboundedReceiver<String>) -> mpsc::UnboundedReceiver<String> {
    let Some(link) = link else { return links };
    let (sender, receiver) = mpsc::unbounded_channel();
    let _ = sender.send(link);
    crate::core::rt::spawn(async move {
        while let Some(link) = links.recv().await {
            let _ = sender.send(link);
        }
    });
    receiver
}
