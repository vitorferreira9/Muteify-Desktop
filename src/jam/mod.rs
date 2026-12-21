//! Jams: people far apart hear the same songs at the same time, with no server of the app's.
//!
//! Who starts the jam is its host. The others connect straight to that computer, through iroh:
//! public relays only help both find each other, and carry the messages, which they cannot read,
//! when a network blocks the direct way. No sound travels: each player gets the song from YouTube,
//! and [`follow`] keeps the guests where the host is.

mod follow;
pub mod wire;

use anyhow::anyhow;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{presets, Connection, ConnectionError, RecvStream, SendStream};
use iroh::{Endpoint, EndpointId};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::time::{interval, sleep, timeout, MissedTickBehavior};
use tokio_util::codec::{FramedRead, FramedWrite, LinesCodec};

use crate::core::prefs::PrefsStore;
use crate::core::rt::{self, Job};
use crate::core::user_error;
use crate::data::matching::Matching;
use crate::player::controller::{OnAir, Player};
use crate::player::queue::{QueueItem, Status};
use follow::Follower;
use wire::{clock, Ask, Now, Song, Tell, MAX_LINE, PROTOCOL};

/// People besides the host.
const MAX_GUESTS: usize = 15;
/// Longest queue guests can add songs to.
const MAX_QUEUE: usize = 1_000;
const ONLINE_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Tries to come back after the connection drops.
const RETRIES: usize = 4;
const RETRY_TIMEOUT: Duration = Duration::from_secs(8);
/// The host speaks at least every [`REPEAT_MS`]: silent this long, it is gone.
const SILENCE: Duration = Duration::from_secs(12);
const RETRY_DELAY: Duration = Duration::from_secs(2);
/// The host repeats what plays this often even when nothing changes.
const REPEAT_MS: i64 = 5_000;
/// A position this far from what the guests expect is news: a seek, a stall.
const SURPRISE_MS: i64 = 50;
const STEP: Duration = Duration::from_millis(250);
/// The code the host closes a connection with when no one else fits; any other means the end.
const FULL: u32 = 1;

#[derive(Clone, PartialEq, Debug, Default)]
pub enum State {
    #[default]
    Out,
    /// Out, because of what this string resource says.
    Ended(&'static str),
    Starting,
    Hosting { code: String, people: Vec<String> },
    Joining,
    /// `live` is false while the connection is being recovered.
    Guest { people: Vec<String>, live: bool },
}

impl State {
    pub fn is_on(&self) -> bool {
        matches!(self, State::Hosting { .. } | State::Guest { .. })
    }
    pub fn people(&self) -> &[String] {
        match self {
            State::Hosting { people, .. } | State::Guest { people, .. } => people,
            _ => &[],
        }
    }
}

pub struct Jam {
    player: Arc<Player>,
    matching: Arc<Matching>,
    prefs: Arc<PrefsStore>,
    state: watch::Sender<State>,
    job: Mutex<Job>,
    endpoint: Mutex<Option<Endpoint>>,
    /// Counts the jams, so a job already told to stop changes nothing any more.
    turn: Mutex<u64>,
}

impl Jam {
    pub fn new(player: Arc<Player>, matching: Arc<Matching>, prefs: Arc<PrefsStore>) -> Arc<Self> {
        Arc::new(Self { player, matching, prefs, state: watch::Sender::default(), job: Mutex::default(), endpoint: Mutex::default(), turn: Mutex::default() })
    }
    pub fn watch(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }

    /// Starts a jam with what plays here.
    pub fn host(self: &Arc<Self>) {
        let turn = self.end(State::Starting);
        let this = self.clone();
        self.job.lock().unwrap().start(async move {
            if let Err(e) = this.run_host(turn).await {
                log::warn!("could not start a jam: {e:#}");
                this.ended(turn, "jam_error_start");
            }
        });
    }

    /// Joins the jam of an invite.
    pub fn join(self: &Arc<Self>, code: &str) {
        let Some(host) = wire::host_of(code) else {
            self.end(State::Ended("jam_error_invite"));
            return;
        };
        // One's own invite.
        if matches!(&*self.state.borrow(), State::Hosting { code: own, .. } if own == code) {
            return;
        }
        let turn = self.end(State::Joining);
        let this = self.clone();
        self.job.lock().unwrap().start(async move {
            let why = this.run_guest(host, turn).await;
            this.ended(turn, why);
        });
    }

    /// Leaves the jam; the host's ends for everyone.
    pub fn leave(&self) {
        self.end(State::Out);
    }

    /// Leaves as the app closes, giving the goodbye a moment to go out.
    pub fn close(&self) {
        self.job.lock().unwrap().cancel();
        let Some(endpoint) = self.endpoint.lock().unwrap().take() else { return };
        let (done, wait) = std::sync::mpsc::channel();
        rt::spawn(async move {
            endpoint.close().await;
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(Duration::from_secs(1));
    }

    /// Runs `change` unless jam `turn` is over already.
    fn during<R>(&self, turn: u64, change: impl FnOnce() -> R) -> Option<R> {
        let now = self.turn.lock().unwrap();
        (*now == turn).then(change)
    }
    fn ended(&self, turn: u64, why: &'static str) {
        if self.during(turn, || ()).is_some() {
            self.end(State::Ended(why));
        }
    }

    /// Ends the jam there is, and returns the number of the one that comes next.
    fn end(&self, state: State) -> u64 {
        let mut turn = self.turn.lock().unwrap();
        *turn += 1;
        // Called from the job too: nothing here waits, so it finishes before it is cancelled.
        self.job.lock().unwrap().cancel();
        if let Some(endpoint) = self.endpoint.lock().unwrap().take() {
            // Tells the others, too.
            rt::spawn(async move { endpoint.close().await });
        }
        self.player.stop_following();
        self.state.send_replace(state);
        *turn
    }

    fn my_name(&self) -> String {
        wire::name(&self.prefs.get().display_name)
    }

    async fn open(&self, hosting: bool, turn: u64) -> anyhow::Result<Endpoint> {
        // A new key each time: an old invite opens nothing.
        let builder = Endpoint::builder(presets::N0);
        let builder = if hosting { builder.alpns(vec![PROTOCOL.to_vec()]) } else { builder };
        let endpoint = builder.bind().await.map_err(|e| anyhow!("{e:#}"))?;
        self.during(turn, || *self.endpoint.lock().unwrap() = Some(endpoint.clone()));
        Ok(endpoint)
    }

    // ---- The host ----

    async fn run_host(self: &Arc<Self>, turn: u64) -> anyhow::Result<()> {
        let endpoint = self.open(true, turn).await?;
        timeout(ONLINE_TIMEOUT, endpoint.online()).await.map_err(|_| user_error("jam_error_start"))?;
        let me = self.my_name();
        let code = wire::invite(endpoint.id());
        self.during(turn, || self.state.send_replace(State::Hosting { code, people: vec![me.clone()] }));

        let now = watch::Sender::new(None::<Now>);
        let people = watch::Sender::new(vec![me]);
        // Guests by the order they came, each with a number to take them out by.
        let mut guests: Vec<(u64, String)> = Vec::new();
        let (joined, mut joins) = mpsc::unbounded_channel::<(u64, Option<String>)>();
        let mut next = 0;
        // Dropped with this future, and every guest's task with it.
        let mut tasks = tokio::task::JoinSet::new();
        let (player, publish) = (self.player.clone(), now.clone());
        tasks.spawn(async move { announce(&player, &publish).await });
        loop {
            tokio::select! {
                incoming = endpoint.accept() => {
                    let Some(incoming) = incoming else { return Err(anyhow!("the endpoint closed")) };
                    next += 1;
                    let (id, joined, player) = (next, joined.clone(), self.player.clone());
                    let (now, people) = (now.subscribe(), people.subscribe());
                    let full = tasks.len() > MAX_GUESTS;
                    tasks.spawn(async move {
                        let Ok(Ok(connection)) = timeout(CONNECT_TIMEOUT, incoming).await else { return };
                        if full {
                            connection.close(FULL.into(), b"full");
                            connection.closed().await;
                            return;
                        }
                        if let Err(e) = serve(&connection, id, &joined, now, people, &player).await {
                            log::info!("a guest left: {e:#}");
                        }
                        let _ = joined.send((id, None));
                    });
                }
                Some(_) = tasks.join_next() => {}
                Some((id, name)) = joins.recv() => {
                    guests.retain(|(g, _)| *g != id);
                    guests.extend(name.map(|name| (id, name)));
                    let all: Vec<String> = std::iter::once(self.my_name()).chain(guests.iter().map(|(_, n)| n.clone())).collect();
                    people.send_replace(all.clone());
                    self.state.send_modify(|s| if let State::Hosting { people, .. } = s { *people = all });
                }
            }
        }
    }

    // ---- A guest ----

    /// Follows the host until the jam is over; returns why it is.
    async fn run_guest(self: &Arc<Self>, host: EndpointId, turn: u64) -> &'static str {
        let endpoint = match self.open(false, turn).await {
            Ok(endpoint) => endpoint,
            Err(e) => {
                log::warn!("could not join a jam: {e:#}");
                return "jam_error_join";
            }
        };
        let (wishes, mut wished) = mpsc::unbounded_channel();
        let mut inside = false;
        let mut tries = 0;
        loop {
            let connection = timeout(if inside { RETRY_TIMEOUT } else { CONNECT_TIMEOUT }, endpoint.connect(host, PROTOCOL)).await;
            if let Ok(Ok(connection)) = connection {
                if !inside {
                    self.during(turn, || self.player.start_following(wishes.clone()));
                }
                let mut heard = false;
                if let Err(e) = self.listen(&connection, &mut wished, &mut heard, turn).await {
                    log::info!("the jam's connection ended: {e:#}");
                }
                if let Some(ConnectionError::ApplicationClosed(close)) = connection.close_reason() {
                    return if close.error_code == FULL.into() { "jam_full" } else { "jam_over" };
                }
                inside |= heard;
                if heard {
                    tries = 0;
                }
            }
            tries += 1;
            if tries >= if inside { RETRIES } else { 2 } {
                return if inside { "jam_lost" } else { "jam_error_join" };
            }
            self.state.send_modify(|s| if let State::Guest { live, .. } = s { *live = false });
            sleep(RETRY_DELAY).await;
        }
    }

    async fn listen(&self, connection: &Connection, wished: &mut mpsc::UnboundedReceiver<QueueItem>, heard: &mut bool, turn: u64) -> anyhow::Result<()> {
        let (mut send, mut receive) = lines(connection.open_bi().await?);
        say(&mut send, &Ask::Hello { name: self.my_name() }).await?;
        let mut follower = Follower::new(self.player.clone());
        let mut progress = self.player.progress();
        let mut step = interval(STEP);
        step.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut steps = 0u32;
        let mut last_word = Instant::now();
        // Songs whose video is still being looked up.
        let (found, mut finds) = mpsc::unbounded_channel::<QueueItem>();
        loop {
            tokio::select! {
                line = receive.next() => match read::<Tell>(line).inspect(|_| last_word = Instant::now())? {
                    Tell::People(people) => {
                        *heard = true;
                        let people = people.iter().take(MAX_GUESTS + 1).map(|p| wire::name(p)).collect();
                        self.during(turn, || self.state.send_replace(State::Guest { people, live: true }));
                    }
                    Tell::Pong { sent, host } => follower.clocks.answer(sent, host, clock()),
                    Tell::Now(now) => {
                        follower.hear(now);
                        follower.step();
                    }
                },
                _ = progress.changed() => follower.step(),
                _ = step.tick() => {
                    // Often at first, to know the host's clock soon.
                    if steps < 8 || steps % 12 == 0 {
                        say(&mut send, &Ask::Ping { sent: clock() }).await?;
                    }
                    steps += 1;
                    if last_word.elapsed() > SILENCE {
                        return Err(anyhow!("the host went silent"));
                    }
                    follower.step();
                }
                Some(item) = wished.recv() => {
                    let (matching, found) = (self.matching.clone(), found.clone());
                    rt::spawn(async move {
                        let mut item = item;
                        if item.video_id.is_none() && item.is_saved() {
                            item.video_id = matching.video_for(item.track_id, &[]).await.ok().flatten();
                        }
                        let _ = found.send(item);
                    });
                }
                Some(item) = finds.recv() => {
                    if item.video_id.is_some() {
                        say(&mut send, &Ask::Add(Song::from(&item))).await?;
                    }
                }
            }
        }
    }
}

type Send = FramedWrite<SendStream, LinesCodec>;
type Receive = FramedRead<RecvStream, LinesCodec>;

fn lines((send, receive): (SendStream, RecvStream)) -> (Send, Receive) {
    let codec = LinesCodec::new_with_max_length(MAX_LINE);
    (FramedWrite::new(send, codec.clone()), FramedRead::new(receive, codec))
}

async fn say(send: &mut Send, message: &impl Serialize) -> anyhow::Result<()> {
    Ok(send.send(serde_json::to_string(message)?).await?)
}

fn read<T: DeserializeOwned>(line: Option<Result<String, tokio_util::codec::LinesCodecError>>) -> anyhow::Result<T> {
    Ok(serde_json::from_str(&line.ok_or_else(|| anyhow!("closed"))??)?)
}

/// Tells one guest what plays and who is here, and takes what they ask.
async fn serve(
    connection: &Connection,
    id: u64,
    joined: &mpsc::UnboundedSender<(u64, Option<String>)>,
    mut now: watch::Receiver<Option<Now>>,
    mut people: watch::Receiver<Vec<String>>,
    player: &Arc<Player>,
) -> anyhow::Result<()> {
    let (mut send, mut receive) = lines(timeout(CONNECT_TIMEOUT, connection.accept_bi()).await??);
    let Ask::Hello { name } = read(timeout(CONNECT_TIMEOUT, receive.next()).await?)? else { return Err(anyhow!("no hello")) };
    joined.send((id, Some(wire::name(&name))))?;
    now.mark_changed();
    loop {
        tokio::select! {
            line = receive.next() => match read(line)? {
                Ask::Ping { sent } => say(&mut send, &Tell::Pong { sent, host: clock() }).await?,
                Ask::Add(song) => {
                    if let Some(item) = song.wish().filter(|_| player.state().queue.len() < MAX_QUEUE) {
                        player.enqueue(item, false);
                    }
                }
                Ask::Hello { .. } => {}
            },
            changed = now.changed() => {
                changed?;
                let latest = now.borrow_and_update().clone();
                if let Some(latest) = latest {
                    say(&mut send, &Tell::Now(latest)).await?;
                }
            }
            changed = people.changed() => {
                changed?;
                let latest = people.borrow_and_update().clone();
                say(&mut send, &Tell::People(latest)).await?;
            }
        }
    }
}

/// Publishes what the host plays whenever the guests could not have guessed it.
async fn announce(player: &Player, publish: &watch::Sender<Option<Now>>) {
    let (mut state, mut progress) = (player.watch(), player.progress());
    let mut beat = interval(Duration::from_secs(1));
    beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // When the player last said where the song is.
    let (mut position, mut at) = (0, clock());
    let mut playing = false;
    loop {
        let on_air: OnAir = player.on_air();
        let time = clock();
        let plays = on_air.state.status == Status::Playing;
        if on_air.progress.position_ms != position || plays != playing || !plays {
            (position, at, playing) = (on_air.progress.position_ms, time, plays);
        }
        let now = Now::new(&on_air, position, at);
        let news = publish.borrow().as_ref().is_none_or(|before| is_news(before, &now, time));
        if news {
            publish.send_replace(Some(now));
        }
        tokio::select! {
            r = state.changed() => if r.is_err() { return },
            r = progress.changed() => if r.is_err() { return },
            _ = beat.tick() => {}
        }
    }
}

fn is_news(before: &Now, now: &Now, time: i64) -> bool {
    before.phase != now.phase
        || before.songs != now.songs
        || (before.position_at(time) - now.position_at(time)).abs() > SURPRISE_MS
        || time - before.at > REPEAT_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use wire::Phase;

    #[test]
    fn only_surprises_are_news() {
        let now = |phase, position_ms, at| Now { phase, position_ms, at, songs: Vec::new() };
        let before = now(Phase::Playing, 10_000, 0);
        assert!(!is_news(&before, &now(Phase::Playing, 11_010, 1_000), 1_000));
        assert!(is_news(&before, &now(Phase::Playing, 30_000, 1_000), 1_000));
        assert!(is_news(&before, &now(Phase::Paused, 11_000, 1_000), 1_000));
        assert!(is_news(&before, &now(Phase::Playing, 16_000, 6_000), 6_000));
    }
}
