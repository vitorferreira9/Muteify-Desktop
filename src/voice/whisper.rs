//! Turns a recorded request into text on this computer, with Whisper. Its models are downloaded
//! once, when the user first needs them, and can be removed.

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::{watch, Mutex};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::core::{data_dir, http, strings, user_error};

/// One revision of the files, so that they are always those the checksums below are of.
const SOURCE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1";

#[derive(Debug, PartialEq)]
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    /// The text that describes it.
    pub about: &'static str,
    pub bytes: i64,
    sha256: &'static str,
    window: Window,
}

/// How much sound a model looks at. Less is faster, but makes the smaller ones repeat themselves.
#[derive(Debug, PartialEq)]
enum Window {
    /// 30 seconds, as it was made for.
    Whole,
    /// The longest request there can be.
    Request,
    /// What was said.
    Speech,
}

impl Window {
    /// In fiftieths of a second, 0 being the whole.
    fn size(&self, samples: usize) -> i32 {
        match self {
            Window::Whole => 0,
            Window::Request => 512,
            Window::Speech => (samples / 320 + 100).clamp(300, 512) as i32,
        }
    }
}

pub const MODELS: [Model; 3] = [
    Model {
        id: "tiny-q5_1",
        name: "Whisper Tiny",
        about: "whisper_tiny",
        bytes: 32_152_673,
        sha256: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
        window: Window::Whole,
    },
    Model {
        id: "base-q5_1",
        name: "Whisper Base",
        about: "whisper_base",
        bytes: 59_707_625,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
        window: Window::Request,
    },
    Model {
        id: "small-q5_1",
        name: "Whisper Small",
        about: "whisper_small",
        bytes: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        window: Window::Speech,
    },
];

/// Downloaded by itself: it mishears names much less than the others, for half a second more.
const DEFAULT: &Model = &MODELS[2];

/// The model the user picked, or the default.
pub fn model(id: &str) -> &'static Model {
    MODELS.iter().find(|m| m.id == id).unwrap_or(DEFAULT)
}

#[derive(Clone, Default, PartialEq)]
pub struct Status {
    pub installed: Vec<&'static str>,
    /// The model being downloaded, and how much of it came, in percent.
    pub downloading: Option<(&'static str, u8)>,
}

static STATUS: LazyLock<watch::Sender<Status>> = LazyLock::new(|| watch::Sender::new(Status { installed: installed(), downloading: None }));

pub fn status() -> watch::Receiver<Status> {
    STATUS.subscribe()
}

fn file(model: &Model) -> PathBuf {
    data_dir().join("whisper").join(format!("{}.bin", model.id))
}

fn installed() -> Vec<&'static str> {
    MODELS.iter().filter(|m| is_installed(m)).map(|m| m.id).collect()
}

pub fn is_installed(model: &Model) -> bool {
    file(model).exists()
}

pub fn remove(model: &Model) {
    if let Err(e) = std::fs::remove_file(file(model)) {
        log::warn!("could not remove {}: {e}", model.name);
    }
    STATUS.send_modify(|s| s.installed = installed());
}

/// Downloads `model` unless it is here. Waits for another download that is going on.
pub async fn install(model: &'static Model) -> anyhow::Result<()> {
    static ONE: Mutex<()> = Mutex::const_new(());
    let _one = ONE.lock().await;
    if is_installed(model) {
        return Ok(());
    }
    STATUS.send_modify(|s| s.downloading = Some((model.id, 0)));
    let result = download(model).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(file(model).with_extension("part")).await;
    }
    STATUS.send_modify(|s| *s = Status { installed: installed(), downloading: None });
    result.map_err(|e| {
        log::warn!("could not download {}: {e:#}", model.name);
        user_error("voice_error_download")
    })
}

async fn download(model: &'static Model) -> anyhow::Result<()> {
    let target = file(model);
    let part = target.with_extension("part");
    tokio::fs::create_dir_all(target.parent().expect("has a folder")).await?;
    let response = http::client().get(format!("{SOURCE}/ggml-{}.bin", model.id)).send().await?.error_for_status()?;
    let mut stream = response.bytes_stream();
    let mut out = tokio::fs::File::create(&part).await?;
    let mut hash = Sha256::new();
    let mut got = 0i64;
    while let Some(piece) = stream.next().await {
        let piece = piece?;
        out.write_all(&piece).await?;
        hash.update(&piece);
        got += piece.len() as i64;
        anyhow::ensure!(got <= model.bytes, "more than expected came");
        let percent = (got * 100 / model.bytes) as u8;
        STATUS.send_if_modified(|s| {
            let now = Some((model.id, percent));
            let changed = s.downloading != now;
            s.downloading = now;
            changed
        });
    }
    out.flush().await?;
    drop(out);
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    anyhow::ensure!(sum == model.sha256, "the file is not the expected one");
    Ok(tokio::fs::rename(&part, &target).await?)
}

/// The words in `sound`, 16 kHz mono. `names` are ones likely to be said, to be spelled right.
/// Keeps its thread busy meanwhile.
pub fn transcribe(model: &Model, sound: &[i16], names: &[String]) -> anyhow::Result<String> {
    // What the library is compiled for; without them the app would close.
    if !(is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") && is_x86_feature_detected!("f16c")) {
        return Err(user_error("voice_error_cpu"));
    }
    whisper_rs::install_logging_hooks();
    let started = std::time::Instant::now();
    // Read again for each request, in a tenth of a second, instead of keeping its memory.
    let context = WhisperContext::new_with_params(file(model), WhisperContextParameters::default())?;
    let mut state = context.create_state()?;
    let mut sound: Vec<f32> = sound.iter().map(|s| f32::from(*s) / 32_768.0).collect();
    // It wants a second at least, and hears the last word better with some silence after it.
    sound.resize((sound.len() + 4_000).max(17_600), 0.0);
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(strings::code()));
    params.set_n_threads(std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(2, 8)) as i32);
    params.set_audio_ctx(model.window.size(sound.len()));
    params.set_no_timestamps(true);
    params.set_single_segment(true);
    params.set_max_tokens(64);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    let hint = hint(names);
    params.set_initial_prompt(&hint);
    state.full(params, &sound)?;
    let text: String = state.as_iter().map(|s| s.to_string()).collect();
    log::info!("{} took {} ms", model.name, started.elapsed().as_millis());
    Ok(clean(&text))
}

/// The names in a few words, as Whisper takes only some 200 tokens before the sound.
fn hint(names: &[String]) -> String {
    let mut hint = String::new();
    for name in names {
        // It reaches a C library, which ends a text at a zero.
        let name = name.replace('\0', "");
        if hint.chars().count() + name.chars().count() > 300 {
            break;
        }
        if !hint.is_empty() {
            hint.push_str(", ");
        }
        hint.push_str(&name);
    }
    hint
}

/// Without the notes it writes for what is not speech, such as "[Música]" or "(risos)".
fn clean(text: &str) -> String {
    static NOTES: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[[^\]]*\]|\([^)]*\)|♪").expect("valid"));
    let text = NOTES.replace_all(text, " ").split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().any(char::is_alphanumeric) { text } else { String::new() }
}

/// Waits for `model`, telling `on_percent` how much of it came.
pub async fn install_telling(model: &'static Model, on_percent: impl Fn(u8)) -> anyhow::Result<()> {
    let mut installing = std::pin::pin!(install(model));
    loop {
        tokio::select! {
            done = &mut installing => return done,
            () = tokio::time::sleep(Duration::from_millis(100)) => {
                if let Some((_, percent)) = STATUS.borrow().downloading.filter(|(id, _)| *id == model.id) {
                    on_percent(percent);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_not_speech() {
        assert_eq!(clean(" Toca Saturno do BIN."), "Toca Saturno do BIN.");
        assert_eq!(clean(" [Música]"), "");
        assert_eq!(clean(" (risos) próxima ♪"), "próxima");
        assert_eq!(clean(" ..."), "");
    }

    #[test]
    fn the_hint_stays_short() {
        assert_eq!(hint(&["BIN".into(), "B\0K".into()]), "BIN, BK");
        let many = vec!["Zé Neto".to_string(); 200];
        assert!(hint(&many).chars().count() < 420);
    }

    /// Downloads the default model to `MUTEIFY_HOME` and reads the recording in `MUTEIFY_WAV`.
    #[test]
    #[ignore]
    fn live_transcribes() {
        strings::set_language(strings::Language::System);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(install_telling(DEFAULT, |p| print!("{p}% "))).unwrap();
        let wav = std::fs::read(std::env::var("MUTEIFY_WAV").expect("a 16 kHz mono WAV file")).unwrap();
        let sound: Vec<i16> = wav[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        println!("\n{:?}", transcribe(DEFAULT, &sound, &["BIN".into(), "BK".into(), "The Weeknd".into()]));
    }
}
