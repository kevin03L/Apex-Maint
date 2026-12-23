//! Serveur web Axum : routes de santé, contrôle système, en-têtes de sécurité et fichiers statiques.

use std::{net::SocketAddr, path::Path as FsPath, sync::Arc, time::Duration};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use tower_http::services::ServeDir;

pub(crate) mod errors;

mod auth;
mod documents;
mod exploitation;
mod imports;
mod integration;
mod interventions;
mod maintenance;
mod metier;
mod pilotage;
mod referentiel;
mod stock;
mod terrain;
#[cfg(test)]
mod terrain_tests;

/// En-têtes ajoutés par un proxy inverse (nginx, Caddy, Apache, IIS/ARR...).
const PROXY_HEADERS: &[&str] = &[
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
];

/// Informations d'exécution publiées pour l'utilitaire desktop (avec jeton local).
#[derive(Debug, Clone, serde::Serialize)]
pub struct RuntimeInfo {
    pub instance_name: String,
    pub config_fingerprint: String,
    pub config_file: String,
    pub data_dir: String,
    pub log_dir: String,
    pub web_dir: String,
    pub run_mode: String,
    pub mode: String,
    pub pid: u32,
    pub started_at: String,
    pub full_version: String,
}

#[derive(Clone)]
pub struct AppState {
    pub integration_rates: integration::RateLimits,
    pub tls_mode: String,
    pub trusted_proxies: Vec<std::net::IpAddr>,
    pub hsts_max_age: u32,
    pub widget_cache: pilotage::WidgetCache,
    pub files: apex_core::documents::storage::FileStore,
    pub pool: sqlx::SqlitePool,
    pub auth: apex_core::services::Auth,
    pub secure_cookie: bool,
    pub runtime: Arc<RuntimeInfo>,
    pub control_token: String,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
    pub started_at: DateTime<Utc>,
    pub terrain_lock: Arc<tokio::sync::Mutex<()>>,
    pub files_max_size_mb: u32,
}

/// Détermine si la requête provient d'un pair direct sur la boucle locale sans proxy inverse.
pub fn is_direct_local_peer(peer: &SocketAddr, headers: &HeaderMap) -> bool {
    peer.ip().to_canonical().is_loopback()
        && !PROXY_HEADERS.iter().any(|h| headers.contains_key(*h))
}

/// Extrait le jeton d'authentification depuis les en-têtes (X-Maint-Token ou Authorization).
pub fn extract_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-maint-token")
        .or_else(|| headers.get(header::AUTHORIZATION))
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            if let Some(t) = s.strip_prefix("Bearer ") {
                t.trim().to_string()
            } else {
                s.trim().to_string()
            }
        })
}

/// Vérifie si la requête présente le jeton de contrôle local depuis la boucle locale directe.
pub fn is_valid_control_token(headers: &HeaderMap, peer: &SocketAddr, expected: &str) -> bool {
    if !is_direct_local_peer(peer, headers) {
        return false;
    }
    match extract_token(headers) {
        Some(t) => t == expected,
        None => false,
    }
}

/// Construit le routeur HTTP complet.
pub fn router(state: AppState, web_dir: &FsPath) -> Router {
    let api_router = Router::new()
        .merge(auth::routes())
        .merge(referentiel::routes())
        .merge(interventions::routes())
        .merge(stock::routes())
        .merge(maintenance::routes())
        .merge(metier::routes())
        .merge(imports::routes())
        .merge(documents::routes())
        .merge(exploitation::routes())
        .merge(terrain::routes())
        .merge(integration::routes())
        .merge(pilotage::routes())
        .route("/health", get(api_health))
        .route("/system/status", get(api_system_status))
        .route("/system/shutdown", post(api_system_shutdown))
        .fallback(api_fallback_404)
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            documents::upload_limit,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            terrain::synchronize,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard));

    let static_service =
        ServeDir::new(web_dir).fallback(axum::routing::get(minimal_fallback_handler));

    Router::new()
        .nest("/api", api_router)
        .fallback_service(static_service)
        .layer(middleware::from_fn(crate::lenteur::corps))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_headers_middleware,
        ))
        .with_state(state)
}

async fn minimal_fallback_handler() -> (
    StatusCode,
    [(header::HeaderName, &'static str); 1],
    &'static str,
) {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<!DOCTYPE html><html lang=\"fr\"><head><meta charset=\"utf-8\"><title>Apex Maint</title></head><body><h1>Apex Maint</h1><p>IHM web statique indisponible. Renseignez paths.web_dir dans la configuration.</p></body></html>",
    )
}

/// En-têtes de sécurité : CSP, nosniff, DENY, no-referrer, et Cache-Control: no-store sur l'API.
async fn security_headers_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let mut https = state.tls_mode != "off";
    if let Some(ConnectInfo(peer)) = req.extensions().get::<ConnectInfo<SocketAddr>>().copied() {
        if state
            .trusted_proxies
            .iter()
            .any(|ip| ip.to_canonical() == peer.ip().to_canonical())
        {
            https = req
                .headers()
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                == Some("https")
                || https;
            if let Some(ip) = forwarded_client(req.headers(), &state.trusted_proxies) {
                req.extensions_mut()
                    .insert(ConnectInfo(SocketAddr::new(ip, peer.port())));
            }
        }
    }
    req.extensions_mut().insert(RequestHttps(https));
    let is_api = req.uri().path().starts_with("/api/") || req.uri().path() == "/api";
    let mut res = next.run(req).await;
    if is_api
        && (res.status().is_client_error() || res.status().is_server_error())
        && !res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|h| h.starts_with("application/json"))
    {
        let status = res.status();
        let message = match status {
            StatusCode::METHOD_NOT_ALLOWED => "Méthode HTTP non autorisée",
            StatusCode::PAYLOAD_TOO_LARGE => "Corps de requête trop volumineux",
            _ => "Requête refusée",
        };
        let replacement = (
            status,
            Json(serde_json::json!({"error":true,"message":message})),
        )
            .into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        res.headers_mut().remove(header::CONTENT_LENGTH);
        *res.body_mut() = replacement.into_body();
    }
    let h = res.headers_mut();
    if https {
        h.insert(
            "strict-transport-security",
            HeaderValue::from_str(&format!("max-age={}", state.hsts_max_age)).expect("durée HSTS"),
        );
    }
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(self), microphone=(), geolocation=(), payment=()"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );

    if is_api {
        if !h.contains_key(header::CACHE_CONTROL) {
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
    } else {
        if !h.contains_key(header::CACHE_CONTROL) {
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        h.insert(
            "content-security-policy",
            HeaderValue::from_static("default-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'"),
        );
    }
    res
}

/// Adresse du client vue par les proxys de confiance. Chaque proxy ajoute son pair à la fin de
/// `X-Forwarded-For` : on lit donc la liste de droite à gauche, et la première adresse qui
/// n'est pas un proxy de confiance est retenue. Le début de la liste est fourni par le client
/// lui-même et ne doit pas servir à l'audit ni aux limites de débit.
fn forwarded_client(headers: &HeaderMap, trusted: &[std::net::IpAddr]) -> Option<std::net::IpAddr> {
    let mut client = None;
    let values: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    for item in values.iter().rev().flat_map(|v| v.rsplit(',')) {
        let Ok(ip) = item.trim().parse::<std::net::IpAddr>() else {
            break;
        };
        client = Some(ip);
        if !trusted
            .iter()
            .any(|t| t.to_canonical() == ip.to_canonical())
        {
            break;
        }
    }
    client
}

#[cfg(test)]
mod forwarded_tests {
    use super::*;

    #[test]
    fn une_adresse_ajoutee_par_le_client_est_ignoree() {
        let proxy: std::net::IpAddr = "10.0.0.1".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(forwarded_client(&headers, &[proxy]), None);
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 203.0.113.5, 10.0.0.1"),
        );
        assert_eq!(
            forwarded_client(&headers, &[proxy]),
            Some("203.0.113.5".parse().unwrap())
        );
        headers.append("x-forwarded-for", HeaderValue::from_static("198.51.100.7"));
        assert_eq!(
            forwarded_client(&headers, &[proxy]),
            Some("198.51.100.7".parse().unwrap())
        );
    }
}

#[derive(Clone, Copy)]
pub struct RequestHttps(pub bool);

/// Santé du moteur (`GET /api/health`).
async fn api_health(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Json<serde_json::Value> {
    let mut body = serde_json::json!({
        "status": "ok",
        "product": apex_config::version::PRODUCT_NAME,
        "version": apex_config::version::VERSION,
    });
    if is_valid_control_token(&headers, &peer, &state.control_token) {
        body["runtime"] = serde_json::to_value(&*state.runtime).unwrap_or_default();
        body["started_at"] = serde_json::json!(state.started_at.to_rfc3339());
        body["pid"] = serde_json::json!(state.runtime.pid);
    }
    Json(body)
}

/// État système pour l'utilitaire desktop (`GET /api/system/status`).
async fn api_system_status(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    if !is_valid_control_token(&headers, &peer, &state.control_token) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": true,
                "message": "Jeton de contrôle local requis ou pair non autorisé"
            })),
        ));
    }
    Ok(Json(serde_json::json!({
        "status": "ok",
        "product": apex_config::version::PRODUCT_NAME,
        "version": apex_config::version::VERSION,
        "pid": state.runtime.pid,
        "runtime": state.runtime.as_ref(),
        "started_at": state.started_at.to_rfc3339(),
    })))
}

/// Arrêt propre demandé depuis la boucle locale (`POST /api/system/shutdown`).
async fn api_system_shutdown(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    if !is_valid_control_token(&headers, &peer, &state.control_token) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": true,
                "message": "Jeton de contrôle local requis ou pair non autorisé"
            })),
        ));
    }
    let notify = Arc::clone(&state.shutdown_notify);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        notify.notify_waiters();
    });
    Ok(Json(serde_json::json!({
        "status": "shutting_down",
        "message": "Arrêt propre du serveur Apex Maint en cours..."
    })))
}

/// Réponse 404 JSON pour toute route API inconnue.
async fn api_fallback_404() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({
            "error": true,
            "message": "Route API inconnue"
        })),
    )
}
