//! Scripts (phase 5 M2 and M4a): when a cron script is next due, where a script
//! keeps its `$persistentStore` items and its log, and the runner that queues
//! the runs, bounds them by their timeouts and counts how they ended; and, since
//! M4a, what a script may ask of rurge (`host`: `$network`, `$utils`, `$surge`,
//! `$httpClient`, `$notification`), the bounded gzip reader behind `$utils.ungzip`
//! and the in-memory cookie jar `$httpClient` keeps; and the WebAPI subset of
//! `webapi` (`atob`/`btoa`, `TextEncoder`/`TextDecoder`, `URL`,
//! `URLSearchParams`, the `crypto` calls and the `fetch` adapter). Nothing here
//! knows JavaScript: the engine is M2b's (it waits for the owner's answer to the
//! phase 5 design's Q1), the runner takes it as an `Executor`, and
//! `host::ScriptHost` is implemented by `rurge-engine`.

pub mod cookies;
pub mod engine;
mod files;
pub mod host;
#[cfg(test)]
mod log_capture;
pub mod logs;
pub mod runner;
pub mod schedule;
pub mod store;
pub mod utils;
pub mod webapi;
