//! GPUI drives the UI on its own executor; networking (reqwest, websockets)
//! needs Tokio. One shared multi-threaded Tokio runtime runs in the background.

use std::future::Future;
use std::sync::OnceLock;
use tokio::runtime::{Handle, Runtime};

static RT: OnceLock<Runtime> = OnceLock::new();

pub fn handle() -> Handle {
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("driftcord-net")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
    .handle()
    .clone()
}

/// Run `fut` on Tokio and await its result from any executor (e.g. GPUI's).
pub fn spawn<F>(fut: F) -> impl Future<Output = F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let jh = handle().spawn(fut);
    async move { jh.await.expect("background task panicked") }
}
