//! A web server only this computer can reach, for what the window cannot load by itself: the
//! page of the YouTube player (which needs a web address), the audio of downloaded songs and
//! the covers kept on disk. Its address holds a random secret, so other programs and web
//! pages cannot use it.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::core::rt;
use crate::data::covers::Covers;
use crate::data::downloads::Downloads;

#[derive(Clone)]
struct Files {
    downloads: Arc<Downloads>,
    covers: Arc<Covers>,
}

/// Starts the server and returns its address, secret included.
pub fn start(downloads: Arc<Downloads>, covers: Arc<Covers>) -> std::io::Result<String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let secret = format!("{:032x}", rand::random::<u128>());
    let routes = Router::new()
        .route("/player.html", get(|| async { Html(include_str!("../assets/player.html")) }))
        .route("/audio/{track}", get(audio))
        .route("/cover", get(cover))
        .route("/font.ttf", get(|| async { asset("font/ttf", include_bytes!("../assets/plus_jakarta_sans.ttf")) }))
        .route("/logo.png", get(|| async { asset("image/png", include_bytes!("../assets/logo.png")) }))
        .with_state(Files { downloads, covers });
    let app = Router::new().nest(&format!("/{secret}"), routes);
    rt::spawn(async move {
        let listener = tokio::net::TcpListener::from_std(listener).expect("local server");
        if let Err(e) = axum::serve(listener, app).await {
            log::error!("local server stopped: {e}");
        }
    });
    Ok(format!("http://127.0.0.1:{port}/{secret}"))
}

fn asset(kind: &'static str, bytes: &'static [u8]) -> Response {
    let headers = [(header::CONTENT_TYPE, kind), (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "max-age=86400")];
    (headers, bytes).into_response()
}

async fn cover(State(files): State<Files>, Query(query): Query<HashMap<String, String>>) -> Response {
    let Some(bytes) = files.covers.get(query.get("u").map_or("", String::as_str)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let kind = image::guess_format(&bytes).map_or("image/jpeg", |f| f.to_mime_type());
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "max-age=604800")], bytes).into_response()
}

async fn audio(State(files): State<Files>, Path(track): Path<i64>, headers: HeaderMap) -> Response {
    let Some((path, _)) = files.downloads.find(track) else { return StatusCode::NOT_FOUND.into_response() };
    let kind = if path.extension().is_some_and(|e| e == "webm") { "audio/webm" } else { "audio/mp4" };
    let range = headers.get(header::RANGE).and_then(|r| r.to_str().ok());
    let open = async {
        let mut file = tokio::fs::File::open(&path).await?;
        let size = file.metadata().await?.len();
        let (start, end) = parse_range(range, size).unwrap_or((0, size - 1));
        file.seek(std::io::SeekFrom::Start(start)).await?;
        std::io::Result::Ok((file, size, start, end))
    };
    let Ok((file, size, start, end)) = open.await else { return StatusCode::NOT_FOUND.into_response() };
    let length = end - start + 1;
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length);
    if range.is_some() {
        response = response.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    response.body(Body::from_stream(ReaderStream::new(file.take(length)))).expect("valid response")
}

/// First and last byte of "bytes=10-", "bytes=10-20" or "bytes=-5", both inside the file.
fn parse_range(range: Option<&str>, size: u64) -> Option<(u64, u64)> {
    let (start, end) = range?.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    let (start, end) = match (start.parse::<u64>().ok(), end.parse::<u64>().ok()) {
        (Some(start), end) => (start, end.unwrap_or(last).min(last)),
        (None, Some(tail)) => (size.saturating_sub(tail), last),
        _ => return None,
    };
    (start <= end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::parse_range;

    #[test]
    fn reads_ranges() {
        assert_eq!(parse_range(Some("bytes=10-"), 100), Some((10, 99)));
        assert_eq!(parse_range(Some("bytes=10-500"), 100), Some((10, 99)));
        assert_eq!(parse_range(Some("bytes=-5"), 100), Some((95, 99)));
        assert_eq!(parse_range(Some("bytes=100-"), 100), None);
        assert_eq!(parse_range(None, 100), None);
    }
}
