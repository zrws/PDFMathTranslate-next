//! Authenticated desktop API. Each PDF render and translation runs in an
//! isolated child of this executable and can be reclaimed independently.
mod auth;
mod documents;
mod glossary;
mod process_tree;
mod server;
mod share;
mod web;
mod worker;
pub use web::web;

pub use process_tree::ProcessTree;
pub use server::serve;
use server::{ApiError, ApiResult, App, blocking, child};
mod calls;
mod history_reader;
mod migration;
pub(crate) use migration::import_legacy_history;
mod paper;
mod relocate;
mod store;

use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

pub use store::Store;
pub type Shared = Arc<Mutex<Store>>;

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub fn policy(tier: &str, qps: u64) -> Result<Value> {
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    let (threads, cap, inflight) = match tier {
        "eco" => (cpus.min(2), 2, 4),
        "balanced" => (cpus.saturating_sub(2).clamp(1, 4), 4, 8),
        "performance" => (cpus.saturating_sub(2).clamp(1, 8), 8, 16),
        _ => bail!("无效的资源档位"),
    };
    Ok(json!({
        "tier":tier, "document_concurrency":1, "local_compute_threads":threads,
        "api_qps_cap":qps.clamp(1, cap), "api_inflight_limit":inflight,
        "preview_concurrency":1, "gpu":false,
    }))
}
