//! Requests by voice: the microphone records one sentence, Whisper writes it down on this computer,
//! YouTube Music finds the song, and a small notice over every program shows how it goes.

pub mod mic;
pub mod notice;
pub mod song;
pub mod whisper;
