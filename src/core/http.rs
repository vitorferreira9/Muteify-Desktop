//! One shared HTTP client: its connection pool is reused by importers, covers and the updater.

use std::sync::LazyLock;
use std::time::Duration;

use super::{strings::t, UserError};

/// Longest a request may keep its caller waiting, from connecting to the last byte.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(15))
        .pool_idle_timeout(Duration::from_secs(60))
        .build()
        .expect("HTTP client")
});

pub fn client() -> &'static reqwest::Client {
    &CLIENT
}

pub struct Response {
    pub code: u16,
    pub body: String,
}

/// GET returning status and body; network failures become a [`UserError`].
pub async fn get(url: &str, headers: &[(&str, &str)]) -> anyhow::Result<Response> {
    send(client().get(url), headers).await
}

pub async fn post_json(url: &str, json: &serde_json::Value, headers: &[(&str, &str)]) -> anyhow::Result<Response> {
    send(client().post(url).json(json), headers).await
}

async fn send(mut request: reqwest::RequestBuilder, headers: &[(&str, &str)]) -> anyhow::Result<Response> {
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let result = async {
        let response = request.timeout(REQUEST_TIMEOUT).send().await?;
        Ok::<_, reqwest::Error>(Response { code: response.status().as_u16(), body: response.text().await? })
    }
    .await;
    result.map_err(|e| {
        log::warn!("request failed: {}", e.without_url());
        UserError(t("error_offline")).into()
    })
}
