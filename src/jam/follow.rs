//! Keeps a guest's player where the host's is. Both play the song from YouTube by themselves;
//! only where it is travels, so what the network delays is known and taken out.

use std::collections::VecDeque;
use std::sync::Arc;

use super::wire::{clock, Now, Phase};
use crate::player::controller::{OnAir, Player};
use crate::player::queue::Status;

/// Pings kept to compare the clocks.
const PINGS: usize = 8;
/// Farther than this, jump; nearer, play a little faster or slower, which nobody hears.
const JUMP_MS: i64 = 700;
const ADRIFT_MS: i64 = 60;
const TOGETHER_MS: i64 = 20;
/// Changes of speed, in the steps YouTube's player has: the first for more than [`FAR_MS`].
const PUSH: f64 = 0.1;
const NUDGE: f64 = 0.05;
const FAR_MS: i64 = 150;
/// Time the player gets to do as told before it is measured or told again.
const SETTLE_MS: i64 = 1_000;
/// What a jump takes, at first; then it is measured.
const FIRST_LEAD_MS: i64 = 200;
/// A jump that missed by more than this is done again, knowing now what it takes.
const MISSED_MS: i64 = 150;
/// While paused, both wait at the same place, this close.
const PAUSED_MS: i64 = 30;
const MAX_LEAD_MS: i64 = 3_000;
/// Positions compared before correcting: a single one may be late.
const SAMPLES: usize = 3;

/// How far ahead the host's clock is, from pings: the quickest answer is the most exact one.
#[derive(Default)]
pub struct Clocks(VecDeque<(i64, i64)>);

impl Clocks {
    pub fn answer(&mut self, sent: i64, host: i64, received: i64) {
        let trip = received - sent;
        if !(0..=10_000).contains(&trip) {
            return;
        }
        if self.0.len() == PINGS {
            self.0.pop_front();
        }
        self.0.push_back((trip, host - (sent + received) / 2));
    }
    fn ahead(&self) -> Option<i64> {
        self.0.iter().min_by_key(|(trip, _)| *trip).map(|(_, ahead)| *ahead)
    }
}

/// What to do about a guest who is `drift` ms past the host, playing at `rate`.
#[derive(Debug, PartialEq)]
enum Fix {
    Nothing,
    Jump,
    Rate(f64),
}

fn fix(drift: i64, rate: f64) -> Fix {
    let correcting = rate != 1.0;
    if drift.abs() > JUMP_MS {
        Fix::Jump
    } else if correcting && (drift.abs() <= TOGETHER_MS || (drift > 0) == (rate > 1.0)) {
        Fix::Rate(1.0)
    } else if correcting || drift.abs() > ADRIFT_MS {
        let by = if drift.abs() > FAR_MS { PUSH } else { NUDGE };
        Fix::Rate(if drift > 0 { 1.0 - by } else { 1.0 + by })
    } else {
        Fix::Nothing
    }
}

pub struct Follower {
    player: Arc<Player>,
    pub clocks: Clocks,
    now: Option<Now>,
    /// The songs of `now` are not in the player yet; true when the current one is another.
    unshown: Option<bool>,
    /// Nothing is measured or repeated before this.
    settled_at: i64,
    /// Not told to play again before this.
    play_again_at: i64,
    lead: i64,
    /// The last thing done was a jump: the first drift after it says how wrong `lead` was.
    jumped: bool,
    /// The jump is a second try: the next correction is by speed.
    retried: bool,
    rate: f64,
    position: i64,
    drifts: VecDeque<i64>,
}

impl Follower {
    pub fn new(player: Arc<Player>) -> Self {
        Self {
            player,
            clocks: Clocks::default(),
            now: None,
            unshown: None,
            settled_at: 0,
            play_again_at: 0,
            lead: FIRST_LEAD_MS,
            jumped: false,
            retried: false,
            rate: 1.0,
            position: -1,
            drifts: VecDeque::new(),
        }
    }

    /// The host said what plays.
    pub fn hear(&mut self, now: Now) {
        let song = |n: &Now| n.items().first().map(|s| (s.uid, s.video_id.clone()));
        let changed = self.now.as_ref().is_none_or(|before| song(before) != song(&now));
        let listed = changed || self.now.as_ref().is_some_and(|before| before.songs != now.songs);
        self.now = Some(now);
        if listed {
            self.unshown = Some(changed || self.unshown == Some(true));
        }
    }

    fn show(&mut self, changed: bool) {
        let Some(now) = &self.now else { return };
        let items = now.items();
        let away = self.player.on_air().away;
        let known = items.first().is_some_and(|s| s.video_id.is_some());
        let start = match now.phase {
            _ if away || !known => None,
            Phase::Paused => None,
            Phase::Loading => Some(now.position_ms),
            Phase::Playing => Some(self.expected(now) + self.lead),
        };
        self.jumped = now.phase == Phase::Playing;
        self.player.follow(items, now.position_ms, start);
        if changed {
            self.settle();
            self.set_rate(1.0);
        }
    }

    fn expected(&self, now: &Now) -> i64 {
        now.position_at(clock() + self.clocks.ahead().unwrap_or(0))
    }
    fn settle(&mut self) {
        self.settled_at = clock() + SETTLE_MS;
        self.drifts.clear();
    }
    fn set_rate(&mut self, rate: f64) {
        if self.rate != rate {
            self.rate = rate;
            self.player.follow_rate(rate);
        }
    }
    fn jump(&mut self, to: i64) {
        self.player.follow_seek((to + self.lead).max(0));
        self.jumped = true;
        self.set_rate(1.0);
        self.settle();
    }

    /// Compares both players and corrects this one. Called often, and whenever it reports.
    pub fn step(&mut self) {
        // Where to start is not known before the clocks are compared.
        if self.clocks.ahead().is_none() {
            return;
        }
        if let Some(changed) = self.unshown.take() {
            self.show(changed);
        }
        let me = self.player.on_air();
        let Some(now) = self.now.clone() else { return };
        if me.state.current().is_none() || me.away {
            self.position = me.progress.position_ms;
            return;
        }
        let expected = self.expected(&now);
        let moved = me.progress.position_ms != self.position;
        self.position = me.progress.position_ms;
        let settled = clock() >= self.settled_at;
        match (now.phase, me.state.status) {
            (_, Status::Resolving | Status::Idle) => {}
            // The host is not playing: wait, right where it will go on.
            (Phase::Paused | Phase::Loading, Status::Playing) => {
                self.player.follow_pause();
                self.set_rate(1.0);
                self.settle();
            }
            (Phase::Paused | Phase::Loading, Status::Paused) => {
                if me.video.is_some() && (me.progress.position_ms - now.position_ms).abs() > PAUSED_MS {
                    self.player.follow_seek(now.position_ms);
                }
            }
            (Phase::Paused | Phase::Loading, _) => {}
            (Phase::Playing, Status::Paused) => {
                let known = now.songs.first().is_some_and(|s| s.clone().item().video_id.is_some());
                let ending = me.progress.duration_ms > 0 && expected > me.progress.duration_ms - 1_500;
                // A message says why the song cannot play here: wait for the next one.
                if !known || ending || me.state.message.is_some() || clock() < self.play_again_at {
                    return;
                }
                let near = me.video.is_some() && (me.progress.position_ms - expected).abs() < JUMP_MS;
                self.player.follow_play((!near).then_some((expected + self.lead).max(0)));
                self.jumped = !near;
                self.play_again_at = clock() + SETTLE_MS;
                self.settle();
            }
            (Phase::Playing, Status::Buffering) => {}
            (Phase::Playing, Status::Playing) if moved && settled => self.correct(&me, expected),
            (Phase::Playing, Status::Playing) => {}
        }
    }

    fn correct(&mut self, me: &OnAir, expected: i64) {
        self.drifts.push_back(me.progress.position_ms - expected);
        if self.drifts.len() < SAMPLES {
            return;
        }
        let mut sorted: Vec<i64> = self.drifts.iter().copied().collect();
        sorted.sort_unstable();
        let drift = sorted[SAMPLES / 2];
        self.drifts.pop_front();
        if std::mem::take(&mut self.jumped) {
            self.lead = (self.lead - drift).clamp(0, MAX_LEAD_MS);
            if drift.abs() > MISSED_MS && !std::mem::replace(&mut self.retried, true) {
                return self.jump(expected);
            }
        }
        self.retried = false;
        match fix(drift, self.rate) {
            Fix::Nothing => {}
            Fix::Jump => self.jump(expected),
            Fix::Rate(rate) => self.set_rate(rate),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quickest_ping_sets_the_clock() {
        let mut clocks = Clocks::default();
        assert_eq!(clocks.ahead(), None);
        // The host is 1000 ahead. The slow answer came back late, and would say 800.
        clocks.answer(0, 1_050, 500);
        clocks.answer(1_000, 2_010, 1_020);
        clocks.answer(9_000, 1, 8_000);
        assert_eq!(clocks.ahead(), Some(1_000));
    }

    #[test]
    fn small_drifts_are_nudged_and_big_ones_jumped() {
        assert_eq!(fix(30, 1.0), Fix::Nothing);
        assert_eq!(fix(200, 1.0), Fix::Rate(0.9));
        assert_eq!(fix(-100, 1.0), Fix::Rate(1.05));
        assert_eq!(fix(-100, 1.1), Fix::Rate(1.05));
        assert_eq!(fix(-10, 1.05), Fix::Rate(1.0));
        assert_eq!(fix(40, 1.05), Fix::Rate(1.0));
        assert_eq!(fix(-2_000, 1.05), Fix::Jump);
    }
}
