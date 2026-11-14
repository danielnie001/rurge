//! Scripts (phase 5 M2): when a cron script is next due, where a script keeps
//! its `$persistentStore` items and its log, and the runner that queues the
//! runs, bounds them by their timeouts and counts how they ended. Nothing here
//! knows JavaScript: the engine is M2b's (it waits for the owner's answer to
//! the phase 5 design's Q1), and the runner takes it as an `Executor`.

mod files;
#[cfg(test)]
mod log_capture;
pub mod logs;
pub mod runner;
pub mod schedule;
pub mod store;
