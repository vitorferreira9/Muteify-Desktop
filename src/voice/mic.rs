//! Records one spoken request: from the moment it starts to the silence after it.

use std::collections::VecDeque;
use std::time::Duration;
use windows::Win32::Media::Audio::*;

/// What Whisper works with; Windows converts from what the microphone has.
const RATE: u32 = 16_000;
/// Milliseconds of each piece of sound.
const PIECE: u32 = 50;
const PIECE_SAMPLES: usize = (RATE * PIECE / 1000) as usize;
/// Pieces waiting to be filled: as long as this thread may be late without losing sound.
const BUFFERS: usize = 8;

const fn pieces(ms: u32) -> usize {
    (ms / PIECE) as usize
}

/// Nobody spoke.
const GIVE_UP: usize = pieces(5_000);
/// The silence that ends a request.
const PAUSE: usize = pieces(700);
/// Shorter noises, such as a click, are not speech.
const SPEECH: usize = pieces(200);
/// A request never takes longer: with loud noise around, the silence never comes.
const LONGEST: usize = pieces(10_000);
/// How far back the quietest moment is looked for, which tells the noise of the room.
const ROOM: usize = pieces(3_000);
/// Of how loud the speech is, what is still part of it. Keeps a fan or a keyboard that starts
/// meanwhile from holding the request open.
const FADED: f32 = 0.1;
/// The quietest speech, of 32,768.
const FAINTEST: f32 = 250.0;

#[derive(Debug, PartialEq)]
pub enum Heard {
    /// 16 kHz, mono.
    Speech(Vec<i16>),
    Nothing,
    /// There is no microphone, or Windows keeps it from the app.
    NoMicrophone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    Listening,
    Over,
    Nobody,
}

/// Tells speech from the noise of the room by how loud each piece is.
#[derive(Default)]
struct Ear {
    heard: usize,
    speech: usize,
    /// How loud the pieces of speech were, added up.
    loud: f32,
    quiet: usize,
    room: VecDeque<f32>,
}

impl Ear {
    fn hear(&mut self, loudness: f32) -> Turn {
        self.heard += 1;
        // Some microphones start with plain zeros, which say nothing about the room.
        if loudness > 0.0 {
            self.room.push_back(loudness);
            if self.room.len() > ROOM {
                self.room.pop_front();
            }
        }
        let noise = self.room.iter().copied().fold(f32::INFINITY, f32::min);
        let mut threshold = if noise.is_finite() { (noise * 3.0).max(FAINTEST) } else { FAINTEST };
        if self.spoke() {
            threshold = threshold.max(self.loud / self.speech as f32 * FADED);
        }
        if loudness >= threshold {
            self.speech += 1;
            self.loud += loudness;
            self.quiet = 0;
        } else {
            self.quiet += 1;
            if !self.spoke() && self.quiet >= PAUSE {
                self.speech = 0;
                self.loud = 0.0;
            }
        }
        match self.spoke() {
            true if self.quiet >= PAUSE || self.heard >= LONGEST => Turn::Over,
            false if self.heard >= GIVE_UP => Turn::Nobody,
            _ => Turn::Listening,
        }
    }
    fn spoke(&self) -> bool {
        self.speech >= SPEECH
    }
}

/// Root mean square of the samples.
fn loudness(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// How full a bar of the notice is, 0 to 1.
fn level(loudness: f32) -> f32 {
    ((loudness / 100.0).max(1.0).log10() / 1.8).min(1.0)
}

/// The microphone, open; closed when dropped.
struct Microphone {
    handle: HWAVEIN,
    /// Windows writes to them while the microphone is open, so they stay where they are.
    buffers: Vec<(Box<WAVEHDR>, Box<[i16; PIECE_SAMPLES]>)>,
}

const HEADER: u32 = size_of::<WAVEHDR>() as u32;

impl Microphone {
    fn open() -> Option<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut handle = HWAVEIN::default();
        let failed = unsafe { waveInOpen(Some(&mut handle), WAVE_MAPPER, &format, None, None, CALLBACK_NULL) };
        if failed != 0 {
            log::warn!("could not open the microphone: {failed}");
            return None;
        }
        let mut open = Self { handle, buffers: Vec::new() };
        for _ in 0..BUFFERS {
            let mut samples = Box::new([0i16; PIECE_SAMPLES]);
            let data = windows::core::PSTR(samples.as_mut_ptr().cast());
            let header = Box::new(WAVEHDR { lpData: data, dwBufferLength: (PIECE_SAMPLES * 2) as u32, ..Default::default() });
            open.buffers.push((header, samples));
            let (header, _) = open.buffers.last_mut()?;
            let failed = unsafe { waveInPrepareHeader(handle, &mut **header, HEADER) | waveInAddBuffer(handle, &mut **header, HEADER) };
            if failed != 0 {
                log::warn!("could not record: {failed}");
                return None;
            }
        }
        (unsafe { waveInStart(handle) } == 0).then_some(open)
    }

    /// The piece at `index` when it is full, handing its buffer back to be filled again.
    fn take(&mut self, index: usize) -> Option<Vec<i16>> {
        let (header, samples) = &mut self.buffers[index];
        // Windows changes it from another thread. The structure is packed, so it may be unaligned.
        let flags = unsafe { (&raw const header.dwFlags).read_unaligned() };
        if flags & WHDR_DONE == 0 {
            return None;
        }
        let taken = samples[..(header.dwBytesRecorded as usize / 2).min(PIECE_SAMPLES)].to_vec();
        unsafe { waveInAddBuffer(self.handle, &mut **header, HEADER) };
        Some(taken)
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        unsafe {
            waveInReset(self.handle);
            for (header, _) in &mut self.buffers {
                waveInUnprepareHeader(self.handle, &mut **header, HEADER);
            }
            waveInClose(self.handle);
        }
    }
}

/// Listens until the request is over, telling `on_level` how loud it is. `stop` ends it at once.
/// Keeps its thread busy meanwhile.
pub fn record(stop: impl Fn() -> bool, on_level: impl Fn(f32)) -> Heard {
    const STEP: Duration = Duration::from_millis(10);
    let Some(mut microphone) = Microphone::open() else { return Heard::NoMicrophone };
    let mut ear = Ear::default();
    let mut sound: Vec<i16> = Vec::new();
    let mut next = 0;
    // Counted apart from the sound, which stops coming when the microphone is unplugged.
    let mut waited = Duration::ZERO;
    while !stop() {
        let Some(piece) = microphone.take(next) else {
            waited += STEP;
            if waited > Duration::from_secs(2) {
                log::warn!("the microphone stopped");
                return Heard::NoMicrophone;
            }
            std::thread::sleep(STEP);
            continue;
        };
        waited = Duration::ZERO;
        next = (next + 1) % BUFFERS;
        let loud = loudness(&piece);
        on_level(level(loud));
        sound.extend(piece);
        match ear.hear(loud) {
            Turn::Listening => {}
            Turn::Over => break,
            // A microphone Windows keeps from the app gives plain zeros.
            Turn::Nobody if ear.room.is_empty() => return Heard::NoMicrophone,
            Turn::Nobody => return Heard::Nothing,
        }
    }
    if ear.spoke() { Heard::Speech(sound) } else { Heard::Nothing }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays (loudness, milliseconds) to an ear; what it decides, and after how long.
    fn play(parts: &[(f32, u32)]) -> (Turn, u32) {
        let mut ear = Ear::default();
        for (loudness, ms) in parts {
            for _ in 0..pieces(*ms) {
                let turn = ear.hear(*loudness);
                if turn != Turn::Listening {
                    return (turn, ear.heard as u32 * PIECE);
                }
            }
        }
        (Turn::Listening, ear.heard as u32 * PIECE)
    }

    #[test]
    fn a_request_ends_with_the_silence_after_it() {
        assert_eq!(play(&[(60.0, 500), (3000.0, 1500), (60.0, 3000)]), (Turn::Over, 2700));
        // A breath between words does not end it.
        assert_eq!(play(&[(60.0, 500), (3000.0, 600), (60.0, 500), (3000.0, 600), (60.0, 3000)]), (Turn::Over, 2900));
        // In a noisy room.
        assert_eq!(play(&[(400.0, 500), (4000.0, 1500), (400.0, 3000)]), (Turn::Over, 2700));
        // A fan that starts meanwhile.
        assert_eq!(play(&[(60.0, 500), (4000.0, 1500), (350.0, 3000)]), (Turn::Over, 2700));
    }

    #[test]
    fn noise_is_not_speech() {
        assert_eq!(play(&[(60.0, 9000)]), (Turn::Nobody, 5000));
        assert_eq!(play(&[(0.0, 9000)]), (Turn::Nobody, 5000));
        assert_eq!(play(&[(60.0, 500), (5000.0, 100), (60.0, 9000)]), (Turn::Nobody, 5000));
        assert_eq!(play(&[(900.0, 9000)]), (Turn::Nobody, 5000));
    }

    #[test]
    fn a_request_has_an_end() {
        let talk: Vec<(f32, u32)> = (0..40).flat_map(|_| [(3000.0, 400), (60.0, 100)]).collect();
        assert_eq!(play(&talk), (Turn::Over, 10_000));
    }

    /// Shows how loud the real microphone is: `cargo test shows_loudness -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn shows_loudness() {
        let mut microphone = Microphone::open().expect("a microphone");
        let mut loud = Vec::new();
        for next in (0..BUFFERS).cycle() {
            while loud.len() < pieces(6_000) {
                if let Some(piece) = microphone.take(next) {
                    loud.push(loudness(&piece) as u32);
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if loud.len() >= pieces(6_000) {
                break;
            }
        }
        println!("{loud:?}");
    }
}
