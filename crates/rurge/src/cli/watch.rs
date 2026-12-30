use super::api_client::{ApiClient, ClientError};
use super::control::{self, ControlArgs};
use clap::Subcommand;
use serde::Serialize;
use serde_json::Value;
use std::io::{self, Write};
use std::num::NonZeroU64;
use std::process::ExitCode;
use std::time::Duration;
use tokio::time::{Instant, sleep_until};

#[derive(Subcommand)]
pub enum WatchCommand {
    /// Show download and upload speeds every second until Ctrl+C
    Speed {
        #[command(flatten)]
        control: ControlArgs,
        /// Print one JSON object per line, in bytes per second
        #[arg(long)]
        json: bool,
        /// Stop after N samples (N must be positive)
        #[arg(long, value_name = "N")]
        count: Option<NonZeroU64>,
    },
}

#[derive(Serialize)]
struct Speed {
    #[serde(rename = "in")]
    down: u64,
    #[serde(rename = "out")]
    up: u64,
}

impl Speed {
    fn print(&self, json: bool) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        if json {
            writeln!(stdout, "{}", serde_json::to_string(self)?)?;
        } else {
            writeln!(
                stdout,
                "in {}/s, out {}/s",
                control::fmt_bytes(self.down),
                control::fmt_bytes(self.up)
            )?;
        }
        stdout.flush()
    }
}

enum Source {
    Speed,
    Traffic,
}

impl Source {
    fn rates(&self, body: &Value) -> Option<Speed> {
        // In /v1/traffic, total.in and total.out are cumulative byte counts.
        let (down, up) = match self {
            Self::Speed => (&body["in"], &body["out"]),
            Self::Traffic => {
                let total = &body["total"];
                (&total["inCurrentSpeed"], &total["outCurrentSpeed"])
            }
        };
        Some(Speed {
            down: down.as_u64()?,
            up: up.as_u64()?,
        })
    }

    async fn sample(&mut self, client: &ApiClient) -> Result<Speed, ExitCode> {
        loop {
            let path = match self {
                Self::Speed => "/v1/traffic/speed",
                Self::Traffic => "/v1/traffic",
            };
            match client.get(path).await {
                Ok((404, _)) | Err(ClientError::BodyLost { status: 404 })
                    if matches!(self, Self::Speed) =>
                {
                    *self = Self::Traffic;
                    continue;
                }
                Ok((status @ 200..=299, body)) => {
                    if let Some(speed) = self.rates(&body) {
                        return Ok(speed);
                    }
                    eprintln!("error: {path} returned invalid speed data (HTTP {status})");
                }
                Err(e @ ClientError::BodyLost { status: 200..=299 }) => {
                    eprintln!("error: {path} {e}");
                }
                Ok((status, _)) | Err(ClientError::BodyLost { status }) => {
                    eprintln!("error: {path} failed (HTTP {status})");
                    if matches!(status, 401 | 403) {
                        return Err(ExitCode::from(2));
                    }
                }
                Err(ClientError::BadBody(_)) => eprintln!("error: {path} returned invalid JSON"),
                Err(e) => eprintln!("error: cannot reach rurge at {}: {e}", client.base()),
            }
            return Err(ExitCode::FAILURE);
        }
    }
}

async fn watch(client: &ApiClient, json: bool, count: Option<NonZeroU64>) -> ExitCode {
    let mut source = Source::Speed;
    let mut written = 0;
    loop {
        let next = Instant::now() + Duration::from_secs(1);
        let speed = match source.sample(client).await {
            Ok(speed) => speed,
            Err(code) => return code,
        };
        if let Err(e) = speed.print(json) {
            if e.kind() == io::ErrorKind::BrokenPipe {
                return ExitCode::SUCCESS;
            }
            eprintln!("error: cannot write speed: {e}");
            return ExitCode::FAILURE;
        }
        written += 1;
        if count.is_some_and(|n| n.get() == written) {
            return ExitCode::SUCCESS;
        }
        sleep_until(next).await;
    }
}

pub fn run(cmd: WatchCommand) -> anyhow::Result<ExitCode> {
    let WatchCommand::Speed {
        control,
        json,
        count,
    } = cmd;
    let client = control::client(&control)?;
    control::block_on(async {
        tokio::select! {
            biased;
            signal = tokio::signal::ctrl_c() => match signal {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: cannot listen for Ctrl+C: {e}");
                    ExitCode::FAILURE
                }
            },
            code = watch(&client, json, count) => code,
        }
    })
}
