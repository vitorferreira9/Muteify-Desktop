//! The app's own async runtime: work started here goes on whatever the screens do.

use std::future::Future;
use std::sync::LazyLock;
use tokio::task::{AbortHandle, JoinHandle};

static RUNTIME: LazyLock<tokio::runtime::Runtime> =
    LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("async runtime"));

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    RUNTIME.spawn(future)
}

/// Runs `future` on the app's runtime and waits for it, from any other executor.
pub async fn run<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    spawn(future).await.expect("task does not panic")
}

/// One piece of background work at a time: starting another cancels the one before.
#[derive(Default)]
pub struct Job(Option<AbortHandle>);

impl Job {
    pub fn start<F>(&mut self, future: F)
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.cancel();
        self.0 = Some(spawn(future).abort_handle());
    }
    pub fn cancel(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
    pub fn is_active(&self) -> bool {
        self.0.as_ref().is_some_and(|h| !h.is_finished())
    }
}
