//! One Muteify at a time: opening it again, or a `muteify://` link, brings the running one to
//! the front and hands it the link.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
use tokio::sync::mpsc;

use crate::core::{data_dir, rt, text::java_hash};

/// A pipe per data folder, so a development run does not meet the installed app.
fn pipe() -> String {
    format!(r"\\.\pipe\muteify-{:08x}", java_hash(&data_dir().to_string_lossy()))
}

/// Longest link taken from another process; a share code is under 6 KB.
const MAX_LINK: u64 = 16 * 1024;

/// Becomes the running instance and returns the links later ones hand over (empty when just
/// opened again), or gives `link` to the one already running and returns None.
pub fn claim(link: Option<String>) -> Option<mpsc::UnboundedReceiver<String>> {
    let (sender, receiver) = mpsc::unbounded_channel();
    let (tx, rx) = std::sync::mpsc::channel();
    rt::spawn(async move {
        match ServerOptions::new().first_pipe_instance(true).create(pipe()) {
            Ok(server) => {
                let _ = tx.send(true);
                serve(server, sender).await;
            }
            Err(_) => {
                let handed = async {
                    let mut running = ClientOptions::new().open(pipe())?;
                    running.write_all(link.unwrap_or_default().as_bytes()).await?;
                    running.shutdown().await
                };
                if let Err(e) = handed.await {
                    log::warn!("could not reach the running app: {e}");
                }
                let _ = tx.send(false);
            }
        }
    });
    rx.recv().unwrap_or(false).then_some(receiver)
}

async fn serve(mut server: NamedPipeServer, links: mpsc::UnboundedSender<String>) {
    loop {
        if server.connect().await.is_err() {
            return;
        }
        let Ok(next) = ServerOptions::new().create(pipe()) else { return };
        let connected = std::mem::replace(&mut server, next);
        let links = links.clone();
        rt::spawn(async move {
            let mut text = String::new();
            let _ = connected.take(MAX_LINK).read_to_string(&mut text).await;
            let _ = links.send(text);
        });
    }
}
