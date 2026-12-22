//! En-têtes HTTP de l'application et du service worker : rien ne doit empêcher son
//! enregistrement, la mise en cache des fichiers ni la resynchronisation.
#[allow(dead_code)]
mod common;
use common::Server;

const CSP: &str = "default-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

/// Fichiers que le service worker pré-charge : un seul absent fait échouer `cache.addAll`.
fn cached_assets() -> Vec<String> {
    let source =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../static/sw.js"))
            .unwrap();
    let list = source
        .split_once("const STATIC_ASSETS = [")
        .and_then(|(_, rest)| rest.split_once("];"))
        .expect("liste STATIC_ASSETS")
        .0;
    list.split('\'')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn service_worker_et_ressources_en_cache_sont_servis_sans_session() {
    let server = Server::start("pwa-entetes");
    let assets = cached_assets();
    assert!(assets.len() > 10, "{assets:?}");
    for path in assets.iter().map(String::as_str).chain(["/sw.js"]) {
        let r = server.session_call("GET", path, None, None);
        assert_eq!(r.status, 200, "{path}");
        assert_eq!(r.header("content-security-policy"), Some(CSP), "{path}");
        assert_eq!(
            r.header("x-content-type-options"),
            Some("nosniff"),
            "{path}"
        );
        assert_eq!(
            r.header("cross-origin-resource-policy"),
            Some("same-origin"),
            "{path}"
        );
        // « no-cache » impose la revalidation sans interdire la mise en cache.
        assert_eq!(r.header("cache-control"), Some("no-cache"), "{path}");
        // Ces deux en-têtes isoleraient la page et bloqueraient des ressources.
        assert_eq!(r.header("cross-origin-embedder-policy"), None, "{path}");
        if path.ends_with(".js") {
            // Le navigateur refuse d'enregistrer un script sans type JavaScript.
            let kind = r.header("content-type").unwrap_or_default();
            assert!(kind.contains("javascript"), "{path} : {kind}");
        }
    }
}

#[test]
fn les_reponses_de_l_api_ne_sont_jamais_mises_en_cache() {
    let server = Server::start("pwa-api");
    let r = server.session_call("GET", "/api/offline/snapshot", None, None);
    assert_eq!(r.status, 401);
    assert_eq!(r.header("cache-control"), Some("no-store"));
}
