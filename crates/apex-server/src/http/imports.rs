//! Routes de l'assistant d'importation et du connecteur IA.

use std::net::SocketAddr;

use apex_core::{
    import::{self, parse::MAX_FILE_BYTES},
    llm,
    services::Session,
    MaintError, Permission,
};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Path, Query, Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    errors::{body, ApiError, Body, Result},
    AppState,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/imports",
            get(list)
                .post(upload)
                .layer(DefaultBodyLimit::max(MAX_FILE_BYTES)),
        )
        .route("/imports/meta", get(meta))
        .route("/imports/assistance", get(assistance))
        .route("/imports/profiles", get(profiles))
        .route("/imports/profiles/:profile", delete(delete_profile))
        .route(
            "/imports/:id",
            get(get_job)
                .put(update)
                .delete(discard)
                // Les règles de correspondance dépassent la limite générale.
                .layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route("/imports/:id/entity", put(retarget))
        .route("/imports/:id/assist", post(assist))
        .route("/imports/:id/simulate", post(simulate))
        .route("/imports/:id/execute", post(execute))
        .route("/imports/:id/rollback", post(rollback))
        .route("/imports/:id/rejects", get(rejects))
        .route("/imports/:id/profiles", post(save_profile))
        .route("/imports/:id/profiles/:profile", put(apply_profile))
        .route("/llm/config", get(llm_get).put(llm_save))
        .route("/llm/test", post(llm_test))
}

#[derive(Deserialize)]
struct SiteQuery {
    site_id: Option<String>,
}

#[derive(Deserialize)]
struct UploadQuery {
    site_id: Option<String>,
    filename: String,
    profile: Option<String>,
}

async fn upload(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<UploadQuery>,
    request: Request,
) -> Result<(StatusCode, Json<Value>)> {
    // Le droit est vérifié avant de lire le fichier.
    session.actor.require_permission(Permission::ImportsRun)?;
    let bytes = Bytes::from_request(request, &()).await.map_err(|e| {
        ApiError(if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            MaintError::PayloadTooLarge("Fichier trop volumineux (10 Mio au maximum)".into())
        } else {
            MaintError::BadRequest("Fichier illisible".into())
        })
    })?;
    let job = import::create(
        &state.pool,
        &session.actor,
        import::Upload {
            site_id: query.site_id,
            filename: query.filename,
            profile: query.profile.unwrap_or_else(|| "auto".into()),
            bytes: bytes.to_vec(),
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(job)))
}

async fn list(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<SiteQuery>,
) -> Result<Json<Vec<Value>>> {
    Ok(Json(
        import::list(&state.pool, &session.actor, query.site_id.as_deref()).await?,
    ))
}

async fn meta(Extension(session): Extension<Session>) -> Result<Json<Value>> {
    Ok(Json(import::meta(&session.actor)?))
}

/// État du connecteur, sans secret, pour proposer l'assistance à l'importateur.
async fn assistance(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Result<Json<Value>> {
    session.actor.require_permission(Permission::ImportsRun)?;
    Ok(Json(llm::status(&state.pool).await?))
}

async fn get_job(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    Ok(Json(import::get(&state.pool, &session.actor, &id).await?))
}

async fn update(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    input: Body<import::Edit>,
) -> Result<Json<Value>> {
    Ok(Json(
        import::update(&state.pool, &session.actor, &id, body(input)?).await?,
    ))
}

async fn discard(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    import::discard(&state.pool, &session.actor, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retarget {
    dataset: String,
    entity: String,
}

async fn retarget(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    input: Body<Retarget>,
) -> Result<Json<Value>> {
    let input = body(input)?;
    Ok(Json(
        import::retarget(
            &state.pool,
            &session.actor,
            &id,
            &input.dataset,
            &input.entity,
        )
        .await?,
    ))
}

async fn assist(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    Ok(Json(
        import::assist(&state.pool, &state.files, &session.actor, &id).await?,
    ))
}

async fn simulate(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    Ok(Json(
        import::simulate(&state.pool, &session.actor, &id).await?,
    ))
}

/// Réserve le lot puis l'exécute en tâche de fond ; l'IHM suit la progression.
async fn execute(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Value>)> {
    let prepared = import::prepare(&state.pool, &session.actor, &id).await?;
    let pool = state.pool.clone();
    tokio::spawn(async move { import::execute(&pool, prepared).await });
    Ok((
        StatusCode::ACCEPTED,
        Json(import::get(&state.pool, &session.actor, &id).await?),
    ))
}

async fn rollback(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    Ok(Json(
        import::rollback(&state.pool, &session.actor, &id).await?,
    ))
}

async fn rejects(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<Response> {
    let csv = import::rejects(&state.pool, &session.actor, &id).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"lignes-rejetees.csv\"",
            ),
        ],
        csv,
    )
        .into_response())
}

async fn profiles(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Result<Json<Value>> {
    Ok(Json(import::profiles(&state.pool, &session.actor).await?))
}

async fn save_profile(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    input: Body<import::SaveProfile>,
) -> Result<(StatusCode, Json<Value>)> {
    let saved = import::save_profile(&state.pool, &session.actor, &id, body(input)?).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyProfile {
    dataset: String,
}

async fn apply_profile(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path((id, profile)): Path<(String, String)>,
    input: Body<ApplyProfile>,
) -> Result<Json<Value>> {
    let input = body(input)?;
    Ok(Json(
        import::apply_profile(&state.pool, &session.actor, &id, &profile, &input.dataset).await?,
    ))
}

async fn delete_profile(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(profile): Path<String>,
) -> Result<StatusCode> {
    import::delete_profile(&state.pool, &session.actor, &profile).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn llm_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Result<Json<Value>> {
    Ok(Json(
        llm::get(&state.pool, &state.files, &session.actor).await?,
    ))
}

async fn llm_save(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(session): Extension<Session>,
    input: Body<llm::Save>,
) -> Result<Json<Value>> {
    let ip = peer.ip().to_string();
    Ok(Json(
        llm::save(
            &state.pool,
            &state.files,
            &session.actor,
            body(input)?,
            Some(&ip),
        )
        .await?,
    ))
}

async fn llm_test(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Result<Json<Value>> {
    Ok(Json(
        llm::test(&state.pool, &state.files, &session.actor).await?,
    ))
}
