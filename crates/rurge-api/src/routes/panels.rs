use crate::{
    App,
    error::{ApiError, ApiResult},
};
use axum::Json;
use axum::extract::{State, rejection::JsonRejection};
use axum::http::{StatusCode, header};
use rurge_engine::{PanelError, PanelView};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub struct Panels {
    panels: Vec<PanelView>,
}

#[derive(Deserialize)]
pub struct Refresh {
    panel_name: String,
}

type Private<T> = ([(header::HeaderName, &'static str); 1], Json<T>);

fn private<T>(data: T) -> Private<T> {
    ([(header::CACHE_CONTROL, "no-store")], Json(data))
}

pub async fn list(State(app): State<App>) -> ApiResult<Private<Panels>> {
    let panels = app.engine.panels().await.map_err(api_error)?;
    Ok(private(Panels { panels }))
}

pub async fn refresh(
    State(app): State<App>,
    body: Result<Json<Refresh>, JsonRejection>,
) -> ApiResult<Private<PanelView>> {
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid panel request"))?;
    if request.panel_name.trim().is_empty() {
        return Err(ApiError::bad_request("panel_name is required"));
    }
    app.engine
        .refresh_panel(&request.panel_name)
        .await
        .map(private)
        .map_err(api_error)
}

fn api_error(error: PanelError) -> ApiError {
    let status = match error {
        PanelError::NotFound => StatusCode::NOT_FOUND,
        PanelError::Static => StatusCode::BAD_REQUEST,
        PanelError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        PanelError::Busy => StatusCode::TOO_MANY_REQUESTS,
        PanelError::InvalidResult => StatusCode::UNPROCESSABLE_ENTITY,
        PanelError::Script(outcome) => super::scripting::outcome_status(outcome),
    };
    ApiError::new(status, error.message())
}
