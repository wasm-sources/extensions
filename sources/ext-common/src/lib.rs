mod cases;
mod net;

pub use cases::{CaseFailure, run_cases};
pub use net::{Net, Request, Response};
pub use suwayomi_source_api as api;
#[cfg(feature = "markdown")]
pub mod markdown;
#[cfg(feature = "nextjs")]
pub mod nextjs;
mod rate_limit;
pub use rate_limit::RateLimit;
pub mod metadata;
#[cfg(feature = "webview")]
pub mod webview;
#[cfg(all(feature = "webview", not(target_arch = "wasm32")))]
pub mod webview_tape;
