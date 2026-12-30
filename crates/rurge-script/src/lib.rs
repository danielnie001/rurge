//! Scripts (phase 5 M2 and M4a): when a cron script is next due, where a script
//! keeps its `$persistentStore` items and its log, the runner that queues the
//! runs, bounds them by their timeouts and counts how they ended, the embedded
//! QuickJS-NG `engine` (`QuickJs` implementing `Executor<ScriptJob>`), and the
//! M2 `globals` bindings (`$environment`, `$script`, `$argument`, `$done`,
//! `console.log`, `setTimeout`/`clearTimeout`, `$persistentStore`, `$cronexp`,
//! and `$event`); and, since M4a, what a script may ask of rurge (`host`:
//! `$network`, `$utils`, `$surge`, `$httpClient`, `$notification`), the bounded
//! gzip reader behind `$utils.ungzip` and the in-memory cookie jar
//! `$httpClient` keeps; and the WebAPI subset of `webapi` (`atob`/`btoa`,
//! `TextEncoder`/`TextDecoder`, `URL`, `URLSearchParams`, the `crypto` calls
//! and the `fetch` adapter). `host::ScriptHost` is implemented by
//! `rurge-engine` (wired with HTTP hooks in M3b and host globals in M4b).

mod bindings;
mod convert;
pub mod cookies;
pub mod engine;
mod files;
mod globals;
pub mod host;
#[cfg(test)]
mod log_capture;
pub mod logs;
mod recent_logs;
pub mod runner;
pub mod schedule;
pub mod store;
pub mod utils;
pub mod value;
pub mod webapi;
