//! Routes des compléments métier : zones, causes de panne, qualification, réouverture,
//! gammes d'opérations et planning des techniciens.

use std::net::SocketAddr;

use apex_core::{
    interventions::Intervention,
    metier::{self, Referential},
    services::Session,
};
use axum::{
    extract::{ConnectInfo, Path, Query, State},
    http::StatusCode,
    routing::{get, patch, post, put},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    errors::{body, Body, Result},
    AppState,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/zones", get(list_zones).post(create_zone))
        .route("/zones/:id", patch(update_zone).delete(delete_zone))
        .route("/failure-causes", get(list_causes).post(create_cause))
        .route(
            "/failure-causes/:id",
            patch(update_cause).delete(delete_cause),
        )
        .route("/interventions/:id/approve", post(approve))
        .route("/interventions/:id/reopen", post(reopen))
        .route("/interventions/:id/checklist/:item", put(check_item))
        .route(
            "/maintenance/plans/:id/operations",
            get(operations).put(set_operations),
        )
        .route("/planning", get(planning))
}

#[derive(Deserialize)]
struct SiteQuery {
    site_id: Option<String>,
}

macro_rules! referential_handlers {
    ($kind:expr, $list:ident, $create:ident, $update:ident, $delete:ident) => {
        async fn $list(
            State(state): State<AppState>,
            Extension(session): Extension<Session>,
            Query(query): Query<SiteQuery>,
        ) -> Result<Json<Vec<metier::RefItem>>> {
            Ok(Json(
                metier::list_referential(
                    &state.pool,
                    &session.actor,
                    $kind,
                    query.site_id.as_deref(),
                )
                .await?,
            ))
        }
        async fn $create(
            State(state): State<AppState>,
            ConnectInfo(peer): ConnectInfo<SocketAddr>,
            Extension(session): Extension<Session>,
            input: Body<metier::RefInput>,
        ) -> Result<(StatusCode, Json<metier::RefItem>)> {
            let ip = peer.ip().to_string();
            let item = metier::save_referential(
                &state.pool,
                &session.actor,
                $kind,
                None,
                body(input)?,
                Some(&ip),
            )
            .await?;
            Ok((StatusCode::CREATED, Json(item)))
        }
        async fn $update(
            State(state): State<AppState>,
            ConnectInfo(peer): ConnectInfo<SocketAddr>,
            Extension(session): Extension<Session>,
            Path(id): Path<String>,
            input: Body<metier::RefInput>,
        ) -> Result<Json<metier::RefItem>> {
            let ip = peer.ip().to_string();
            Ok(Json(
                metier::save_referential(
                    &state.pool,
                    &session.actor,
                    $kind,
                    Some(&id),
                    body(input)?,
                    Some(&ip),
                )
                .await?,
            ))
        }
        async fn $delete(
            State(state): State<AppState>,
            ConnectInfo(peer): ConnectInfo<SocketAddr>,
            Extension(session): Extension<Session>,
            Path(id): Path<String>,
        ) -> Result<StatusCode> {
            let ip = peer.ip().to_string();
            metier::delete_referential(&state.pool, &session.actor, $kind, &id, Some(&ip)).await?;
            Ok(StatusCode::NO_CONTENT)
        }
    };
}

referential_handlers!(
    Referential::Zone,
    list_zones,
    create_zone,
    update_zone,
    delete_zone
);
referential_handlers!(
    Referential::FailureCause,
    list_causes,
    create_cause,
    update_cause,
    delete_cause
);

async fn approve(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    input: Body<metier::Approve>,
) -> Result<Json<Intervention>> {
    let ip = peer.ip().to_string();
    Ok(Json(
        metier::approve(&state.pool, &session.actor, &id, body(input)?, Some(&ip)).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reopen {
    reason: String,
}

async fn reopen(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    input: Body<Reopen>,
) -> Result<Json<Intervention>> {
    let ip = peer.ip().to_string();
    let input = body(input)?;
    Ok(Json(
        metier::reopen(&state.pool, &session.actor, &id, &input.reason, Some(&ip)).await?,
    ))
}

async fn check_item(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(session): Extension<Session>,
    Path((id, item)): Path<(String, String)>,
    input: Body<metier::CheckItem>,
) -> Result<Json<Value>> {
    let ip = peer.ip().to_string();
    Ok(Json(
        metier::set_check_item(
            &state.pool,
            &session.actor,
            &id,
            &item,
            body(input)?,
            Some(&ip),
        )
        .await?,
    ))
}

async fn operations(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<Json<Vec<metier::Operation>>> {
    Ok(Json(
        metier::plan_operations(&state.pool, &session.actor, &id).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operations {
    operations: Vec<metier::Operation>,
}

async fn set_operations(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    input: Body<Operations>,
) -> Result<Json<Vec<metier::Operation>>> {
    let ip = peer.ip().to_string();
    let input = body(input)?;
    Ok(Json(
        metier::set_plan_operations(
            &state.pool,
            &session.actor,
            &id,
            input.operations,
            Some(&ip),
        )
        .await?,
    ))
}

async fn planning(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(filter): Query<metier::PlanningFilter>,
) -> Result<Json<Value>> {
    Ok(Json(
        metier::planning(&state.pool, &session.actor, filter).await?,
    ))
}
