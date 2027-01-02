//! Surge-compatible HTTP API (M4 design §5): the phase-1 endpoints, served
//! with axum over the engine's read-only views and the daemon's `Control`.

mod auth;
mod error;
mod har;
mod linger;
mod panels;
mod routes;
mod script_api;
mod tls;

use axum::Router;
use axum::middleware;
use axum::routing::{get, post};
use linger::{Lingering, Peer};
use rurge_config::config::LoadOptions;
use rurge_engine::modules::ModuleStore;
use rurge_engine::profile::ProfileSources;
use rurge_engine::{Control, Engine};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tls::{TlsListener, TlsSource};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub use routes::geoip::GeoIpJson;
pub use routes::resources::UPDATE_LIMIT as EXTERNAL_RESOURCE_UPDATE_LIMIT;
pub use routes::scripting::ScriptLog;
use rurge_engine::control::ScriptApi;
pub use script_api::attach_script_api;

pub use auth::{BAN_DURATION, BAN_FAILURES, BAN_WINDOW};

/// What the API needs from the daemon.
pub struct ApiContext {
    pub engine: Arc<Engine>,
    pub control: Arc<dyn Control>,
    /// The daemon's load options, so `POST /v1/profiles/check` validates the
    /// profile exactly as a reload would.
    pub load_options: LoadOptions,
    /// The downloaded sources of the profile, which `/v1/external_resources`
    /// lists and updates beside the resources of the generation in use. `None`
    /// for a daemon that has none.
    pub sources: Option<Arc<ProfileSources>>,
    /// The modules of the data directory, which the module endpoints change.
    /// `None` for a daemon that keeps none: those endpoints answer 501.
    pub modules: Option<Arc<ModuleStore>>,
}

pub(crate) struct Shared {
    pub(crate) engine: Arc<Engine>,
    pub(crate) control: Arc<dyn Control>,
    pub(crate) load_options: LoadOptions,
    pub(crate) sources: Option<Arc<ProfileSources>>,
    pub(crate) modules: Option<Arc<ModuleStore>>,
    /// Unix seconds when the API came up (`/v1/traffic` `startTime`).
    pub(crate) started_secs: f64,
}

pub(crate) type App = Arc<Shared>;

pub type ServerFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

fn shared(ctx: ApiContext) -> App {
    Arc::new(Shared {
        engine: ctx.engine,
        control: ctx.control,
        load_options: ctx.load_options,
        sources: ctx.sources,
        modules: ctx.modules,
        started_secs: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0),
    })
}

// Only these JSON handlers can be reached by the in-process dispatcher.
// Keep endpoints that may run another script on the external router.
fn script_routes() -> Router<App> {
    Router::new()
        .route(
            "/v1/outbound",
            get(routes::outbound::get_mode).post(routes::outbound::set_mode),
        )
        .route(
            "/v1/outbound/global",
            get(routes::outbound::get_global).post(routes::outbound::set_global),
        )
        .route(
            "/v1/features/{name}",
            get(routes::features::get_feature).post(routes::features::set_feature),
        )
        .route("/v1/policies", get(routes::policies::policies))
        .route("/v1/policies/detail", get(routes::policy_groups::detail))
        .route("/v1/policies/test", post(routes::policies::test))
        .route("/v1/policy_groups", get(routes::policy_groups::groups))
        .route(
            "/v1/policy_groups/select",
            get(routes::policy_groups::selection).post(routes::policy_groups::select),
        )
        .route("/v1/policy_groups/test", post(routes::policy_groups::test))
        .route(
            "/v1/policy_groups/test_results",
            get(routes::policy_groups::test_results),
        )
        .route("/v1/rules", get(routes::policies::rules))
        .route("/v1/requests/recent", get(routes::requests::recent))
        .route("/v1/requests/active", get(routes::requests::active))
        .route("/v1/requests/kill", post(routes::requests::kill))
        .route("/v1/traffic", get(routes::traffic::traffic))
        .route("/v1/dns", get(routes::dns::dns))
        .route("/v1/dns/flush", post(routes::dns::flush))
        .route("/v1/geoip", get(routes::geoip::geoip))
        .route("/v1/scripting", get(routes::misc::scripting))
        .route("/v1/events", get(routes::misc::events))
        .route("/v1/modules", get(routes::modules::list))
}

/// The API's routes, guarded by the `X-Key` layer. They are served the way
/// [`serve`] and [`serve_tls`] do, with
/// `into_make_service_with_connect_info::<Peer>()` over a [`Lingering`]
/// listener, or over the TLS listener that wraps one: the auth layer needs the
/// peer address to count failures and ban a source, and gets it from that and
/// nothing else.
fn router(key: String, ctx: ApiContext) -> (Router, Arc<dyn ScriptApi>) {
    let app = shared(ctx);
    let scripts = script_api::attach(app.clone());
    let auth = Arc::new(auth::AuthState::new(key));
    let metrics = {
        let auth = auth.clone();
        let engine = app.engine.clone();
        move || routes::metrics::metrics(engine, auth.active_bans(std::time::Instant::now()))
    };
    let network = script_routes()
        .route("/v1/metrics", get(metrics))
        .route("/v1/traffic/speed", get(routes::traffic::speed))
        .route("/v1/rurge/http", get(routes::rurge_http::http))
        .route("/v1/rurge/capture", get(routes::capture::status))
        .route("/v1/rurge/capture/sessions", get(routes::capture::sessions))
        .route(
            "/v1/rurge/capture/sessions/{name}",
            get(routes::capture::session),
        )
        .route(
            "/v1/rurge/capture/sessions/{name}/har",
            get(routes::capture::har),
        )
        .route(
            "/v1/rurge/capture/entries/{id}",
            get(routes::capture::entry),
        )
        .route("/v1/rurge/capture/clear", post(routes::capture::clear))
        .route("/v1/mitm/ca", get(routes::mitm::ca))
        .route("/v1/test/dns_delay", post(routes::dns::dns_delay))
        .route("/v1/external_resources", get(routes::resources::list))
        .route(
            "/v1/external_resources/update",
            post(routes::resources::update),
        )
        .route("/v1/profiles/current", get(routes::profiles::current))
        .route("/v1/profiles/reload", post(routes::profiles::reload))
        .route("/v1/profiles/check", post(routes::profiles::check))
        .route("/v1/log/level", post(routes::log::set_level))
        .route("/v1/modules", post(routes::modules::set_enabled))
        .route("/v1/modules/detail", get(routes::modules::detail))
        .route("/v1/rurge/modules/install", post(routes::modules::install))
        .route("/v1/rurge/modules/update", post(routes::modules::update))
        .route("/v1/rurge/modules/remove", post(routes::modules::remove))
        .route(
            "/v1/rurge/modules/arguments",
            post(routes::modules::arguments),
        )
        .route("/v1/scripting/evaluate", post(routes::scripting::evaluate))
        .route("/v1/scripting/cron/evaluate", post(routes::scripting::cron))
        .route("/v1/rurge/scripting/run", post(routes::scripting::run))
        .route("/v1/rurge/scripting/log", get(routes::scripting::log))
        .route("/v1/panels", get(routes::panels::list))
        .route("/v1/panels/refresh", post(routes::panels::refresh))
        .route("/v1/stop", post(routes::misc::stop))
        .fallback(routes::misc::not_found)
        .method_not_allowed_fallback(routes::misc::method_not_allowed)
        .layer(middleware::from_fn_with_state(auth, auth::require_key))
        .route("/panels", get(panels::page))
        .route("/panels/app.js", get(panels::app))
        .route("/panels/style.css", get(panels::style))
        .with_state(app);
    (network, scripts)
}

/// Binds `addr` for the API and says what is bound: the port a `:0` asked for,
/// and a warning when the address is not a loopback one. [`serve`] and
/// [`serve_tls`] both bind here, so that the API binds in one place.
async fn bind(addr: SocketAddr) -> io::Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind(addr).await?;
    let local = listener.local_addr()?;
    if !local.ip().is_loopback() {
        tracing::warn!(
            %local,
            "http-api listens on a non-loopback address: anyone who reaches it with the key controls this rurge"
        );
    }
    Ok((listener, local))
}

/// What the two servers do once `axum::serve` is done: report an error, and
/// wait for the connections that linger, so that a client does not lose the
/// answer to `POST /v1/stop` to the process ending, for `LINGER_TIME` at the
/// most.
async fn stopped(result: io::Result<()>, connections: TaskTracker) {
    if let Err(e) = result {
        tracing::error!(error = %e, "http-api server stopped with an error");
    }
    // The server is done with its connections, or about to drop the last of
    // them. The ones that linger are waited for.
    connections.close();
    connections.wait().await;
}

/// Binds `addr` and returns the bound address plus the server future. The
/// caller spawns the future (the daemon puts it on the engine's task tracker);
/// it completes after `shutdown` is cancelled, in-flight responses finish, and
/// the connections that were let go of have been read away from or have closed,
/// which takes a second at most.
pub async fn serve(
    addr: SocketAddr,
    key: String,
    ctx: ApiContext,
    shutdown: CancellationToken,
) -> io::Result<(SocketAddr, ServerFuture)> {
    let (listener, local) = bind(addr).await?;
    let (app, scripts) = router(key, ctx);
    let listener = Lingering::new(listener);
    let connections = listener.connections();
    let fut = async move {
        let result = axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
            .with_graceful_shutdown(async move { shutdown.cancelled().await })
            .await;
        stopped(result, connections).await;
        drop(scripts);
    };
    Ok((local, Box::pin(fut)))
}

/// `serve`, with TLS around every connection (`http-api-tls`, phase 4 M2
/// design 14.1). The caller has checked `Engine::api_tls` first: without a
/// CA every connection fails its handshake, and there is no plain HTTP.
pub async fn serve_tls(
    addr: SocketAddr,
    key: String,
    ctx: ApiContext,
    shutdown: CancellationToken,
) -> io::Result<(SocketAddr, ServerFuture)> {
    let (listener, local) = bind(addr).await?;
    // asked once for each connection, so that the connections after a reload
    // that brought another CA are signed with that one (the phase 4 / M2c
    // plan's P9)
    let engine = Arc::clone(&ctx.engine);
    let source: TlsSource = Arc::new(move || engine.api_tls());
    let (app, scripts) = router(key, ctx);
    let listener = Lingering::new(listener);
    let connections = listener.connections();
    let listener = TlsListener::new(listener, source, shutdown.clone());
    let fut = async move {
        let result = axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
            .with_graceful_shutdown(async move { shutdown.cancelled().await })
            .await;
        stopped(result, connections).await;
        drop(scripts);
    };
    Ok((local, Box::pin(fut)))
}
