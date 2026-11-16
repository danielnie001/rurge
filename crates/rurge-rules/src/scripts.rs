//! The host a `SCRIPT` rule runs its script through (phase 5 M3 design 4.2):
//! the rules crate hands the name and what the rule knows of the session, and
//! the host answers whether the script matched. Phase 5 M3a has no host:
//! production injects none, and the behaviour of a `SCRIPT` rule is what it
//! was before phase 5 M3 (design 1.2).

use crate::matcher::ResolvedAddrs;
use rurge_config::session::{ProcessInfo, SessionInfo};
use rurge_net::BoxFuture;

/// What a `SCRIPT` rule's script is given (phase 5 M3 design 4.2, 5.8): the
/// session, the process that opened it once the evaluation knows it, and the
/// addresses of the destination only for a rule written with
/// `requires-resolve` (design 5.4). Holds the session's URL and the process
/// path, so it has no `Debug`.
pub struct RuleScriptInput<'a> {
    pub session: &'a SessionInfo,
    pub process: Option<&'a ProcessInfo>,
    pub resolved: Option<&'a ResolvedAddrs>,
}

/// What the host says of one run: matched or not, or no effect with why
/// (a runner's outcome name or why the result could not be read).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleAnswer {
    Matched(bool),
    NoEffect(String),
}

/// Runs the `rule` script of a name for an evaluation; the engine's host in
/// phase 5 M3b, a test double before. No time limit of its own: the
/// script's `timeout` bounds it (design 4.1).
pub trait RuleScripts: Send + Sync {
    fn run<'a>(&'a self, name: &'a str, input: RuleScriptInput<'a>) -> BoxFuture<'a, RuleAnswer>;
}
