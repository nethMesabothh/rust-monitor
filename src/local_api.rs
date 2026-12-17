//! Extra pages for PERSONAL mode only (`--local`): they show names of programs and files on this PC,
//! so they answer 404 everywhere else (multi-machine mode) and always need the viewer token.

use axum::{Json, Router, extract::State, http::StatusCode, routing::{get, post}};
use serde::{Deserialize, Serialize};

use crate::{
    server::AppState,
    startup::{self, StartupEntry, StartupList, SwitchError},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/local/info", get(info))
        .route("/api/v1/local/startup", get(startup_list))
        .route("/api/v1/local/startup/toggle", post(startup_toggle))
}

#[derive(Serialize)]
struct Info {
    /// Does this PC have a startup list (Windows only)?
    startup: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toggle {
    id: String,
    enabled: bool,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

type ApiError = (StatusCode, Json<ErrorBody>);

fn error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(ErrorBody { error: message.into() }))
}

/// 404 unless personal mode is on.
fn require_local(state: &AppState) -> Result<(), ApiError> {
    if state.local_tools_enabled() { Ok(()) } else { Err(error(StatusCode::NOT_FOUND, "not available")) }
}

async fn info(State(state): State<AppState>) -> Result<Json<Info>, ApiError> {
    require_local(&state)?;
    Ok(Json(Info { startup: cfg!(windows) }))
}

async fn startup_list(State(state): State<AppState>) -> Result<Json<StartupList>, ApiError> {
    require_local(&state)?;
    // Reading the registry is quick, but it is blocking work: keep it off the async workers.
    let list = tokio::task::spawn_blocking(startup::list)
        .await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not read the startup list"))?;
    Ok(Json(list))
}

async fn startup_toggle(
    State(state): State<AppState>,
    Json(request): Json<Toggle>,
) -> Result<Json<StartupEntry>, ApiError> {
    require_local(&state)?;
    if !cfg!(windows) {
        return Err(error(StatusCode::NOT_FOUND, "not available"));
    }
    let result = tokio::task::spawn_blocking(move || startup::set_enabled(&request.id, request.enabled))
        .await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not change the entry"))?;
    match result {
        Ok(entry) => Ok(Json(entry)),
        Err(SwitchError::Unknown) => Err(error(StatusCode::NOT_FOUND, "no such startup entry")),
        Err(SwitchError::NotAllowed(why)) => Err(error(StatusCode::FORBIDDEN, why)),
        Err(SwitchError::Failed(why)) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, why)),
    }
}
