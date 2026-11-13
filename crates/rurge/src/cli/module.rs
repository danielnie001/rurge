//! `rurge module list | show | enable | disable | install | update | remove |
//! set | unset`: the modules of a running daemon (`phase 5 M1 design 12`).
//!
//! Every subcommand talks to the daemon's HTTP API, like `rurge status` does,
//! and finds it the same way. What changes a module writes the state and then
//! reloads; the reload's result is printed after the line that says what was
//! done. A stored argument value is a credential (`phase 5 M1 design 14`): it
//! is written to `modules.json` alone, so no line of this tool prints one.

use super::control::{self, ControlArgs};
use clap::{Args, Subcommand};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::process::ExitCode;
use std::time::Duration;

/// How long `install` and `update` wait for the daemon: a download of up to
/// 30 s and a reload (`phase 5 M1 design 12`).
pub const LONG_CALL: Duration = Duration::from_secs(60);

#[derive(Args)]
pub struct ModuleArgs {
    #[command(subcommand)]
    pub command: ModuleCommand,
}

#[derive(Subcommand)]
pub enum ModuleCommand {
    /// List the modules the running rurge found, one per line
    List(ListArgs),
    /// Show one module: its header, its arguments and its text, redacted unless --sensitive
    Show(ShowArgs),
    /// Enable modules by name, then reload
    Enable(NamesArgs),
    /// Disable modules by name, then reload
    Disable(NamesArgs),
    /// Download a module from an http or https URL into the data directory, then reload; it is installed disabled
    Install(InstallArgs),
    /// Download an installed module again from the URL it was installed from, then reload
    Update(NameArgs),
    /// Remove an installed module with its file and its setting, then reload
    Remove(NameArgs),
    /// Store values of the arguments of a module, as <argument>=<value>, then reload; values are never printed
    Set(SetArgs),
    /// Forget stored values of the arguments of a module, then reload
    Unset(UnsetArgs),
}

#[derive(Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub control: ControlArgs,
}

#[derive(Args)]
pub struct ShowArgs {
    #[command(flatten)]
    pub control: ControlArgs,
    /// The name the module was loaded under
    pub name: String,
    /// Show the text of the module as it is, nothing redacted
    #[arg(long)]
    pub sensitive: bool,
}

#[derive(Args)]
pub struct NamesArgs {
    #[command(flatten)]
    pub control: ControlArgs,
    /// The names the modules were loaded under
    #[arg(required = true)]
    pub names: Vec<String>,
}

#[derive(Args)]
pub struct NameArgs {
    #[command(flatten)]
    pub control: ControlArgs,
    /// The name the module was loaded under
    pub name: String,
}

#[derive(Args)]
pub struct InstallArgs {
    #[command(flatten)]
    pub control: ControlArgs,
    /// An http or https URL that gives the text of the module
    pub url: String,
}

#[derive(Args)]
pub struct SetArgs {
    #[command(flatten)]
    pub control: ControlArgs,
    /// The name the module was loaded under
    pub name: String,
    /// One `<argument>=<value>` per item
    #[arg(required = true)]
    pub values: Vec<String>,
}

#[derive(Args)]
pub struct UnsetArgs {
    #[command(flatten)]
    pub control: ControlArgs,
    /// The name the module was loaded under
    pub name: String,
    /// One argument name per item
    #[arg(required = true)]
    pub arguments: Vec<String>,
}

pub fn run(args: ModuleArgs) -> anyhow::Result<ExitCode> {
    match args.command {
        ModuleCommand::List(args) => list(args),
        ModuleCommand::Show(args) => show(args),
        ModuleCommand::Enable(args) => set_enabled(args, true),
        ModuleCommand::Disable(args) => set_enabled(args, false),
        ModuleCommand::Install(args) => install(args),
        ModuleCommand::Update(args) => update(args),
        ModuleCommand::Remove(args) => remove(args),
        ModuleCommand::Set(args) => set(args),
        ModuleCommand::Unset(args) => unset(args),
    }
}

/// One line per module the running configuration found, in its order
/// (`phase 5 M1 design 12`).
fn list(args: ListArgs) -> anyhow::Result<ExitCode> {
    let client = control::client(&args.control)?;
    control::block_on(async {
        let body = match control::expect_2xx(&client, client.get("/v1/modules").await) {
            Ok(body) => body,
            Err(code) => return code,
        };
        if let Some(modules) = body["modules"].as_array() {
            for one in modules {
                println!("{}", one_line(one));
            }
        }
        ExitCode::SUCCESS
    })
}

/// C1: what a module is, where it comes from, and what it came to.
fn one_line(one: &Value) -> String {
    let field = |key: &str| shown(one[key].as_str().unwrap_or_default());
    let mut line = format!(
        "{} ({}, {}",
        field("name"),
        field("type"),
        if one["enabled"].as_bool().unwrap_or(false) {
            "enabled"
        } else {
            "disabled"
        }
    );
    if let Some(version) = one["header"]["version"].as_str().filter(|v| !v.is_empty()) {
        line.push_str(&format!(", version {}", shown(version)));
    }
    line.push_str(&format!(", modified {}", time_of(one)));
    line.push_str(&format!("): {}", outcome(one)));
    line
}

/// C2: when the module's file was written, or `unknown` when it cannot be
/// read.
fn time_of(one: &Value) -> String {
    one["updated-at"]
        .as_u64()
        .map_or_else(|| "unknown".to_string(), utc)
}

/// What a module came to: the lines it laid, or why it is not applied.
fn outcome(one: &Value) -> String {
    match one["load-error"].as_str() {
        Some(error) => format!("not applied: {}", shown(error)),
        None => sections_text(&sections_of(one)),
    }
}

/// The sections of a module and the lines each of them laid, by section name.
/// They are collected into a map of their own: the order of a JSON object is
/// not the one to print sections in.
fn sections_of(one: &Value) -> BTreeMap<String, u64> {
    one["sections"]
        .as_object()
        .map(|sections| {
            sections
                .iter()
                .map(|(name, count)| (name.clone(), count.as_u64().unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default()
}

/// `<section> <lines>, <section> <lines>`; `no line` when a module laid none.
fn sections_text(sections: &BTreeMap<String, u64>) -> String {
    if sections.is_empty() {
        return "no line".to_string();
    }
    sections
        .iter()
        .map(|(name, count)| format!("{} {count}", shown(name)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One module with its header, its arguments and its text (`phase 5 M1 design
/// 12`). The text is redacted unless `--sensitive` asks for it as it is.
fn show(args: ShowArgs) -> anyhow::Result<ExitCode> {
    let client = control::client(&args.control)?;
    let mut path = format!(
        "/v1/modules/detail?name={}",
        url::form_urlencoded::byte_serialize(args.name.as_bytes()).collect::<String>()
    );
    if args.sensitive {
        path.push_str("&sensitive=1");
    }
    control::block_on(async {
        let body = match control::expect_2xx(&client, client.get(&path).await) {
            Ok(body) => body,
            Err(code) => return code,
        };
        print_one(&body);
        ExitCode::SUCCESS
    })
}

/// C3, the lines of one module. Everything that comes from the module goes
/// through `shown`: none of it may write a control sequence into the
/// terminal.
fn print_one(one: &Value) {
    let field = |key: &str| shown(one[key].as_str().unwrap_or_default());
    println!("name: {}", field("name"));
    println!("type: {}", field("type"));
    println!(
        "enabled: {}",
        if one["enabled"].as_bool().unwrap_or(false) {
            "yes"
        } else {
            "no"
        }
    );
    println!("path: {}", field("path"));
    println!("modified: {}", time_of(one));
    let mut header: BTreeMap<&str, &str> = BTreeMap::new();
    for (key, value) in one["header"].as_object().into_iter().flatten() {
        header.insert(key.as_str(), value.as_str().unwrap_or_default());
    }
    if header.is_empty() {
        println!("header: none");
    } else {
        println!("header:");
        for (key, value) in header {
            println!("  {}: {}", shown(key), shown(value));
        }
    }
    let arguments: Vec<String> = one["arguments"]
        .as_array()
        .map(|arguments| {
            arguments
                .iter()
                .map(|argument| shown(argument.as_str().unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default();
    if arguments.is_empty() {
        println!("arguments: none");
    } else {
        println!("arguments: {}", arguments.join(", "));
    }
    match one["load-error"].as_str() {
        Some(error) => println!("load-error: {}", shown(error)),
        None => println!("sections: {}", sections_text(&sections_of(one))),
    }
    match one["text"].as_str() {
        Some(text) => {
            println!("text:");
            // a line break of the text is a line break here; every other
            // control character is escaped
            for line in text.lines() {
                println!("{}", shown(line));
            }
        }
        None => println!("text: (cannot be read)"),
    }
}

/// The names in the order they were given, each of them once.
fn once_each(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        if !out.contains(name) {
            out.push(name.clone());
        }
    }
    out
}

/// `` `a`, `b` ``: names as C4 writes them.
fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{}`", shown(name)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `POST /v1/modules` with one `true` or `false` per name: the answer is the
/// reload's own result, so it is printed as it is (`phase 5 M1 design 11.3`).
fn set_enabled(args: NamesArgs, enabled: bool) -> anyhow::Result<ExitCode> {
    let client = control::client(&args.control)?;
    let names = once_each(&args.names);
    let mut body = Map::new();
    for name in &names {
        body.insert(name.clone(), json!(enabled));
    }
    let line = if enabled { "enabled" } else { "disabled" };
    control::block_on(async {
        let answer = match control::expect_2xx(
            &client,
            client.post("/v1/modules", Value::Object(body)).await,
        ) {
            Ok(body) => body,
            Err(code) => return code,
        };
        println!("{line}: {}", quoted(&names));
        control::print_reload(&answer, true)
    })
}

/// `set`: the items are read before the daemon is asked, and an item that is
/// not `<argument>=<value>` is an error of what was asked for (exit 2, C6):
/// nothing is sent then.
fn set(args: SetArgs) -> anyhow::Result<ExitCode> {
    let mut values: Vec<(String, Value)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for item in &args.values {
        let (argument, value) = argument_value(item).map_err(anyhow::Error::msg)?;
        if !names.contains(&argument) {
            names.push(argument.clone());
        }
        // a value given twice: the later one is the one sent
        values.push((argument, Value::String(value)));
    }
    change_arguments(
        args.control,
        args.name,
        values,
        names,
        "set the arguments of",
    )
}

/// `unset`: the same, with `null` for each value.
fn unset(args: UnsetArgs) -> anyhow::Result<ExitCode> {
    let mut values: Vec<(String, Value)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for argument in &args.arguments {
        if !names.contains(argument) {
            names.push(argument.clone());
        }
        values.push((argument.clone(), Value::Null));
    }
    change_arguments(
        args.control,
        args.name,
        values,
        names,
        "unset the arguments of",
    )
}

/// `POST /v1/rurge/modules/arguments`, then the reload's result
/// (`phase 5 M1 design 11.4`). What is printed is the argument names and the
/// module's name: a value is a credential, and no line of this tool prints
/// one.
fn change_arguments(
    control: ControlArgs,
    name: String,
    values: Vec<(String, Value)>,
    names: Vec<String>,
    verb: &str,
) -> anyhow::Result<ExitCode> {
    let client = control::client(&control)?;
    let mut arguments = Map::new();
    for (argument, value) in values {
        arguments.insert(argument, value);
    }
    let body = json!({"name": name, "arguments": Value::Object(arguments)});
    control::block_on(async {
        let answer = match control::expect_2xx(
            &client,
            client.post("/v1/rurge/modules/arguments", body).await,
        ) {
            Ok(answer) => answer,
            Err(code) => return code,
        };
        println!("{verb} `{}`: {}", shown(&name), quoted(&names));
        control::print_reload(&answer["reload"], true)
    })
}

/// `install`: the daemon downloads the text, answers the name the module now
/// has, and the reload's result (`phase 5 M1 design 11.4`). The URL is a
/// credential, so what is printed is the name alone.
fn install(args: InstallArgs) -> anyhow::Result<ExitCode> {
    let client = control::client(&args.control)?;
    control::block_on(async {
        let answer = match control::expect_2xx(
            &client,
            client
                .post_within(
                    "/v1/rurge/modules/install",
                    json!({"url": args.url}),
                    LONG_CALL,
                )
                .await,
        ) {
            Ok(answer) => answer,
            Err(code) => return code,
        };
        println!(
            "installed `{}`",
            shown(answer["name"].as_str().unwrap_or_default())
        );
        control::print_reload(&answer["reload"], true)
    })
}

/// `update`: downloaded again from the URL it came from. The text may have
/// changed the module's name with it, so the answer's name is the one printed.
fn update(args: NameArgs) -> anyhow::Result<ExitCode> {
    let client = control::client(&args.control)?;
    control::block_on(async {
        let answer = match control::expect_2xx(
            &client,
            client
                .post_within(
                    "/v1/rurge/modules/update",
                    json!({"name": args.name}),
                    LONG_CALL,
                )
                .await,
        ) {
            Ok(answer) => answer,
            Err(code) => return code,
        };
        println!(
            "updated `{}`",
            shown(answer["name"].as_str().unwrap_or_default())
        );
        control::print_reload(&answer["reload"], true)
    })
}

/// `remove`: the file and, unless a local module has the same name, the
/// setting.
fn remove(args: NameArgs) -> anyhow::Result<ExitCode> {
    let client = control::client(&args.control)?;
    let name = args.name;
    control::block_on(async {
        let answer = match control::expect_2xx(
            &client,
            client
                .post("/v1/rurge/modules/remove", json!({"name": name.clone()}))
                .await,
        ) {
            Ok(answer) => answer,
            Err(code) => return code,
        };
        println!("removed `{}`", shown(&name));
        control::print_reload(&answer["reload"], true)
    })
}

/// `secs` after the Unix epoch as `YYYY-MM-DD HH:MM:SS UTC`
/// (`the phase 5 / M1b plan's P7 ⑤`).
///
/// The date is the one of a proleptic Gregorian calendar, which several
/// libraries provide but no crate here does: the days are turned into a year,
/// a month and a day by the integer arithmetic of Howard Hinnant's
/// `civil_from_days`, which needs no table and no leap-year special case.
fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    let (hour, minute, second) = (rest / 3600, (rest % 3600) / 60, rest % 60);
    // 0000-03-01 is the start of an era of 400 years; days are counted from
    // it, not from the epoch, so that a year begins in March and the leap day
    // is the last day of it
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let mut year = yoe + era * 400;
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// `text` with each control character other than the tab written the way
/// `char::escape_default` writes it (`the phase 5 / M1b plan's P7 ⑥`).
///
/// What this prints comes from a module, which may have been downloaded, so
/// none of it may move the terminal's cursor or write a control sequence into
/// it. A line break of a module's text is printed as a line break by the
/// caller, which splits the text itself.
fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && c != '\t' {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// An item of `set`: the argument and the value, split at the first `=`
/// (`the phase 5 / M1b plan's P7 ③`). The error is C6 and quotes nothing of
/// the item.
fn argument_value(item: &str) -> Result<(String, String), String> {
    match item.split_once('=') {
        Some((argument, value)) => Ok((argument.to_string(), value.to_string())),
        None => Err("an item has no \"=\": write each as <argument>=<value>".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The times of `the phase 5 / M1b plan's P7 ⑤`: the epoch, a leap day,
    /// a plain day, the century that is not a leap year, and the last second
    /// a four-digit year can name.
    #[test]
    fn utc_writes_the_time_in_utc() {
        for (secs, text) in [
            (0u64, "1970-01-01 00:00:00 UTC"),
            (951_782_400, "2000-02-29 00:00:00 UTC"),
            (1_700_000_000, "2023-11-14 22:13:20 UTC"),
            (1_793_000_000, "2026-10-26 07:33:20 UTC"),
            (4_107_542_399, "2100-02-28 23:59:59 UTC"),
            (4_107_542_400, "2100-03-01 00:00:00 UTC"),
            (253_402_300_799, "9999-12-31 23:59:59 UTC"),
        ] {
            assert_eq!(utc(secs), text, "{secs}");
        }
    }

    /// Every control character but the tab is written as `escape_default`
    /// writes it, so that a module's text cannot write a control sequence into
    /// the terminal; everything else is printed as it is
    /// (`the phase 5 / M1b plan's P7 ⑥`).
    #[test]
    fn shown_escapes_control_characters_but_the_tab() {
        assert_eq!(shown("a\tb"), "a\tb");
        assert_eq!(shown("\u{1b}[2J"), "\\u{1b}[2J");
        assert_eq!(shown("\u{7}"), "\\u{7}");
        assert_eq!(shown("\r\n"), "\\r\\n");
        assert_eq!(shown("中文 émoji 🎉"), "中文 émoji 🎉");
    }

    /// An item of `set` is split at the first `=`, so a value may hold one;
    /// an item without one is C6, which quotes nothing of the item.
    #[test]
    fn set_items_split_at_the_first_equals_sign() {
        assert_eq!(
            argument_value("a=b=c"),
            Ok(("a".to_string(), "b=c".to_string()))
        );
        assert_eq!(argument_value("a="), Ok(("a".to_string(), String::new())));
        let problem = argument_value("aS3CR3T").expect_err("no `=` is an error");
        assert_eq!(
            problem,
            "an item has no \"=\": write each as <argument>=<value>"
        );
        assert!(!problem.contains("S3CR3T"), "the message quotes the item");
    }
}
