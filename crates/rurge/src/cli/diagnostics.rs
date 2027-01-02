use super::control::{self, ControlArgs, escaped};
use clap::{Args, Subcommand};
use rurge_api::GeoIpJson;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::process::ExitCode;

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    control: ControlArgs,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct GeoIpArgs {
    /// IPv4 or IPv6 address to look up in the daemon's GeoIP and ASN databases
    #[arg(value_name = "IP")]
    ip: IpAddr,
    #[command(flatten)]
    options: Options,
}

#[derive(Subcommand)]
pub enum FlushCommand {
    /// Clear the running daemon's DNS cache
    Dns(Options),
}

pub fn geoip(args: GeoIpArgs) -> anyhow::Result<ExitCode> {
    let ip = args.ip.to_canonical();
    let client = control::client(&args.options.control)?;
    let reply = control::block_on(client.get(&format!("/v1/geoip?ip={ip}")))?;
    Ok(control::finish_request(
        reply,
        "geoip",
        None,
        |body| geoip_output(body, ip, args.options.json),
        |_, _| "GeoIP lookup failed",
    ))
}

fn geoip_output(body: Value, ip: IpAddr, json: bool) -> Option<String> {
    fn number(value: Option<impl ToString>) -> String {
        value.map_or_else(|| "-".to_owned(), |n| n.to_string())
    }

    // Serde also accepts positional arrays for structs.
    body.as_object()?;
    let mut result: GeoIpJson = serde_json::from_value(body).ok()?;
    result.address = result.address.to_canonical();
    if result.address != ip {
        return None;
    }
    if json {
        return serde_json::to_string(&result).ok();
    }
    Some(format!(
        "address: {ip}\ncountry: {}\nasn: {}\norganization: {}\n\
         geoip-db-date (unix): {}\nasn-db-date (unix): {}",
        escaped(result.country.as_deref().unwrap_or("-"), false),
        number(result.asn),
        escaped(result.organization.as_deref().unwrap_or("-"), false),
        number(result.geoip_db_date),
        number(result.asn_db_date),
    ))
}

pub fn flush(command: FlushCommand) -> anyhow::Result<ExitCode> {
    let FlushCommand::Dns(options) = command;
    let client = control::client(&options.control)?;
    let reply = control::block_on(client.post("/v1/dns/flush", json!({})))?;
    Ok(control::finish_request(
        reply,
        "flush dns",
        Some("The result of the DNS cache flush is unknown."),
        |body| {
            let ok = if options.json { r#"{"ok":true}"# } else { "ok" };
            body.as_object()?.is_empty().then(|| ok.to_owned())
        },
        |_, _| "cannot flush the DNS cache",
    ))
}
