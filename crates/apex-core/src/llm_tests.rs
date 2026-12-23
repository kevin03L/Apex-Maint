//! Tests du connecteur IA : chiffrement, droits, anti-SSRF, formats et serveur factice.

use super::*;
use crate::{Permission, Role};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn admin() -> Actor {
    Actor::new("", None, Role::Admin, Permission::ALL.iter().copied())
}

fn files() -> FileStore {
    FileStore::new(std::env::temp_dir().join("apex-llm-tests"), [7; 32])
}

fn input(base_url: &str) -> Save {
    Save {
        enabled: true,
        provider: "compatible".into(),
        model: "modele-test".into(),
        base_url: base_url.into(),
        api_key: Some("sk-secret-de-test-ABCD".into()),
        clear_key: false,
        sample_rows: 5,
        anonymize: true,
        allow_fallback: false,
        timeout_seconds: 5,
        max_tokens: 512,
    }
}

/// Sert une seule réponse et renvoie la requête reçue.
async fn mock(status: &str, body: String) -> (String, tokio::task::JoinHandle<String>) {
    let (url, handle) = mock_sequence(vec![(status.to_string(), body)]).await;
    let first = tokio::spawn(async move { handle.await.unwrap().remove(0) });
    (url, first)
}

/// Sert les réponses dans l'ordre, une connexion chacune, et renvoie les requêtes reçues.
async fn mock_sequence(
    responses: Vec<(String, String)>,
) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let mut requests = Vec::new();
        for (status, body) in responses {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let read = socket.read(&mut buffer).await.unwrap();
                request.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&request).to_string();
                if let Some((head, sent)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if sent.len() >= length {
                        break;
                    }
                }
                if read == 0 {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            requests.push(String::from_utf8_lossy(&request).to_string());
        }
        requests
    });
    (url, handle)
}

fn chat(content: &str) -> String {
    json!({"choices":[{"finish_reason":"stop","message":{"content":content}}]}).to_string()
}

#[tokio::test]
async fn cle_chiffree_jamais_publiee_et_reservee_a_l_administrateur() {
    let pool = crate::db::open(None).await.unwrap();
    let view = save(
        &pool,
        &files(),
        &admin(),
        input("http://127.0.0.1:1/v1"),
        None,
    )
    .await
    .unwrap();
    assert_eq!(view["has_key"], true);
    assert_eq!(view["key_suffix"], "ABCD");
    assert!(!view.to_string().contains("sk-secret"));

    let stored: String = sqlx::query_scalar("SELECT api_key_enc FROM llm_config WHERE id=1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!stored.contains("sk-secret"));
    assert_eq!(files().decrypt(&stored).unwrap(), "sk-secret-de-test-ABCD");

    let audit: String = sqlx::query_scalar(
        "SELECT group_concat(after_json) FROM audit_log WHERE entity='llm_config'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!audit.contains("sk-secret"));

    let responsable = Actor::new(
        "r",
        Some("s".into()),
        Role::Responsable,
        [Permission::SettingsEdit],
    );
    assert!(matches!(
        get(&pool, &files(), &responsable).await,
        Err(MaintError::Forbidden(_))
    ));
    assert!(matches!(
        save(
            &pool,
            &files(),
            &responsable,
            input("http://127.0.0.1:1/v1"),
            None
        )
        .await,
        Err(MaintError::Forbidden(_))
    ));
    assert!(matches!(
        test(&pool, &files(), &responsable).await,
        Err(MaintError::Forbidden(_))
    ));
}

#[tokio::test]
async fn la_cle_ne_suit_pas_un_changement_de_destinataire() {
    let pool = crate::db::open(None).await.unwrap();
    save(
        &pool,
        &files(),
        &admin(),
        input("http://127.0.0.1:1/v1"),
        None,
    )
    .await
    .unwrap();
    let mut keep = input("http://127.0.0.1:1/v1");
    keep.api_key = None;
    let view = save(&pool, &files(), &admin(), keep, None).await.unwrap();
    assert_eq!(view["has_key"], true);
    let mut moved = input("http://127.0.0.1:2/v1");
    moved.api_key = None;
    let view = save(&pool, &files(), &admin(), moved, None).await.unwrap();
    assert_eq!(view["has_key"], false);
}

#[test]
fn urls_dangereuses_refusees() {
    for url in [
        "file:///etc/passwd",
        "ftp://exemple.fr",
        "http://169.254.169.254/latest/meta-data",
        "http://[fe80::1]/v1",
        "http://[::ffff:169.254.169.254]/v1",
        "http://[fd00:ec2::254]/",
        "http://metadata.google.internal/",
        "http://2852039166/",
        "http://0.0.0.0/v1",
        "http://utilisateur:secret@127.0.0.1/v1",
        "http://127.0.0.1/v1?cle=1",
    ] {
        assert!(parse_base_url(url).is_err(), "{url}");
    }
    for url in [
        "http://127.0.0.1:11434/v1",
        "http://192.168.1.10:8000/v1",
        "https://exemple.openai.azure.com/openai/v1",
    ] {
        assert!(parse_base_url(url).is_ok(), "{url}");
    }
}

#[tokio::test]
async fn http_en_clair_refuse_vers_internet() {
    let url = parse_base_url("http://8.8.8.8/v1").unwrap();
    assert!(resolve(&url, &PrivateNetworks::parse("true"))
        .await
        .is_err());
}

#[test]
fn requetes_et_reponses_par_fournisseur() {
    let schema = json!({"type":"object"});
    let prompt = Prompt {
        system: "s",
        user: "u",
        schema: &schema,
        max_tokens: 100,
        allow_fallback: false,
    };
    let anthropic = Anthropic.request("claude-opus-5-6", Some("k"), &prompt);
    assert_eq!(anthropic.path, "/v1/messages");
    assert_eq!(
        anthropic.body["output_config"]["format"]["type"],
        "json_schema"
    );
    // Sans consentement, aucun repli vers un autre modèle n'est demandé.
    assert!(anthropic.body.get("fallbacks").is_none());
    assert!(!anthropic
        .headers
        .iter()
        .any(|(n, _)| *n == "anthropic-beta"));
    let opted = Anthropic.request(
        "claude-opus-5-6",
        Some("k"),
        &Prompt {
            allow_fallback: true,
            ..prompt
        },
    );
    assert_eq!(opted.body["fallbacks"], "default");
    assert!(anthropic.headers.contains(&("x-api-key", "k".into())));
    let haiku = Anthropic.request("claude-haiku-4-5", Some("k"), &prompt);
    assert!(haiku.body.get("fallbacks").is_none());
    assert!(haiku.body["output_config"].get("effort").is_none());
    assert!(Anthropic
        .extract(&json!({"stop_reason":"refusal","content":[]}))
        .is_err());
    assert_eq!(
        Anthropic
            .extract(
                &json!({"content":[{"type":"thinking","thinking":""},{"type":"text","text":"{}"}]})
            )
            .unwrap(),
        "{}"
    );

    let openai = OpenAi.request("m", Some("k"), &prompt);
    assert_eq!(openai.path, "/chat/completions");
    assert_eq!(openai.body["max_completion_tokens"], 100);

    let prompt = Prompt {
        system: "s",
        user: "u",
        schema: &schema,
        max_tokens: 100,
        allow_fallback: false,
    };
    let gemini = Gemini.request("gemini-3.8-flash", Some("k"), &prompt);
    assert_eq!(gemini.path, "/models/gemini-3.8-flash:generateContent");
    assert!(!gemini.path.contains('k') || !gemini.path.contains("key="));
    assert_eq!(
        Gemini
            .extract(&json!({"candidates":[{"content":{"parts":[{"text":"{}"}]}}]}))
            .unwrap(),
        "{}"
    );
    assert!(parse_json("```json\n{\"a\":1}\n```").is_ok());
    assert!(parse_json("voici le résultat : {}").is_err());
    assert!(parse_json("[1,2]").is_err());
}

#[tokio::test]
async fn appel_reussi_erreurs_et_delai() {
    let pool = crate::db::open(None).await.unwrap();
    let store = Arc::new(files());

    let (url, request) = mock("200 OK", chat("{\"ok\":true}")).await;
    save(&pool, &store, &admin(), input(&url), None)
        .await
        .unwrap();
    let result = test(&pool, &store, &admin()).await.unwrap();
    assert_eq!(result["ok"], true, "{result}");
    let request = request.await.unwrap();
    assert!(request.contains("authorization: Bearer sk-secret-de-test-ABCD"));

    for (status, body, expected) in [
        ("401 Unauthorized", "{}".to_string(), "refusée"),
        ("200 OK", chat("pas du JSON"), "non conforme"),
        ("200 OK", "<html>".to_string(), "illisible"),
        ("302 Found", "{}".to_string(), "Redirection"),
    ] {
        let (url, _request) = mock(status, body).await;
        save(&pool, &store, &admin(), input(&url), None)
            .await
            .unwrap();
        let result = test(&pool, &store, &admin()).await.unwrap();
        assert_eq!(result["ok"], false);
        assert!(
            result["message"].as_str().unwrap().contains(expected),
            "{result}"
        );
        assert!(!result.to_string().contains("sk-secret"));
    }

    // Serveur muet : le délai coupe l'appel.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    save(&pool, &store, &admin(), input(&url), None)
        .await
        .unwrap();
    let result = test(&pool, &store, &admin()).await.unwrap();
    assert_eq!(result["ok"], false);
    assert!(
        result["message"].as_str().unwrap().contains("Délai"),
        "{result}"
    );
}

#[tokio::test]
async fn reseau_local_refuse_sans_autorisation_du_serveur() {
    for url in [
        "http://127.0.0.1:11434/v1",
        "http://localhost:11434/v1",
        "https://192.168.1.10/v1",
        "https://10.0.0.5/v1",
        "https://100.64.0.1/v1",
        "https://[::1]/v1",
        "https://[fd12:3456::1]/v1",
    ] {
        let url = parse_base_url(url).unwrap();
        let refused = resolve(&url, &PrivateNetworks::default()).await;
        assert!(refused.unwrap_err().0.contains(PRIVATE_ENV), "{url}");
        assert!(
            resolve(&url, &PrivateNetworks::parse("true")).await.is_ok(),
            "{url}"
        );
    }
    // La liste blanche ne vaut que pour ce qu'elle cite.
    let list = PrivateNetworks::parse("192.168.1.10, ollama.lan");
    let listed = parse_base_url("http://192.168.1.10:8000/v1").unwrap();
    assert!(resolve(&listed, &list).await.is_ok());
    let other = parse_base_url("http://192.168.1.11:8000/v1").unwrap();
    assert!(resolve(&other, &list).await.is_err());
    // Aucune autorisation n'ouvre les métadonnées, les plages réservées ou la diffusion.
    for url in [
        "http://240.0.0.1/v1",
        "http://192.0.0.192/v1",
        "http://224.0.0.1/v1",
        "http://[2002:a9fe:a9fe::1]/v1",
        "http://[::169.254.169.254]/v1",
    ] {
        assert!(parse_base_url(url).is_err(), "{url}");
    }
}

#[tokio::test]
async fn cle_illisible_apres_remplacement_de_la_cle_secrete() {
    let pool = crate::db::open(None).await.unwrap();
    let mut anthropic = input("");
    anthropic.provider = "anthropic".into();
    save(&pool, &files(), &admin(), anthropic.clone(), None)
        .await
        .unwrap();
    let rotated = FileStore::new(std::env::temp_dir().join("apex-llm-tests"), [8; 32]);
    let view = get(&pool, &rotated, &admin()).await.unwrap();
    assert_eq!(view["key_unreadable"], true);
    assert_eq!(view["has_key"], false);
    assert!(active(&pool, &rotated).await.unwrap().is_none());
    let tested = test(&pool, &rotated, &admin()).await.unwrap();
    assert_eq!(tested["ok"], false);
    // Activer sans ressaisir la clé est refusé avec un message clair.
    let mut keep = anthropic.clone();
    keep.api_key = None;
    assert!(matches!(
        save(&pool, &rotated, &admin(), keep, None).await,
        Err(MaintError::BadRequest(_))
    ));
    let view = save(&pool, &rotated, &admin(), anthropic, None)
        .await
        .unwrap();
    assert_eq!(view["key_unreadable"], false);
}

#[test]
fn cle_d_environnement_et_adresses_encapsulees() {
    assert!(env_key_allowed("anthropic", "", ""));
    assert!(!env_key_allowed(
        "compatible",
        "https://attaquant.exemple/v1",
        ""
    ));
    assert!(!env_key_allowed(
        "compatible",
        "https://attaquant.exemple/v1",
        "ia.lan"
    ));
    assert!(env_key_allowed(
        "compatible",
        "https://ia.lan:8443/v1",
        "IA.LAN"
    ));
    for address in ["64:ff9b::10.0.0.1", "2002:c0a8:010a::1", "::ffff:127.0.0.1"] {
        assert!(local_ip(address.parse().unwrap()), "{address}");
    }
    assert!(forbidden_ip("64:ff9b:1::1".parse().unwrap()));
}

#[tokio::test]
async fn raisonnement_desactive_puis_reprise_sans_le_champ_pour_un_serveur_strict() {
    let pool = crate::db::open(None).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = FileStore::new(dir.path().into(), [1; 32]);
    let refusal = r#"{"error":"unknown field reasoning_effort"}"#;
    for status in ["400 Bad Request", "422 Unprocessable Entity"] {
        let (url, server) = mock_sequence(vec![
            (status.into(), refusal.into()),
            ("200 OK".into(), chat(r#"{"ok":true}"#)),
        ])
        .await;
        save(&pool, &store, &admin(), input(&url), None)
            .await
            .unwrap();
        let result = test(&pool, &store, &admin()).await.unwrap();
        assert_eq!(result["ok"], true, "{result}");
        let requests = server.await.unwrap();
        assert!(requests[0].contains(r#""reasoning_effort":"none""#));
        assert!(!requests[1].contains("reasoning_effort"));
    }
    // Un second refus est rendu tel quel : pas de troisième essai.
    let (url, server) = mock_sequence(vec![
        ("400 Bad Request".into(), refusal.into()),
        ("400 Bad Request".into(), refusal.into()),
    ])
    .await;
    save(&pool, &store, &admin(), input(&url), None)
        .await
        .unwrap();
    let result = test(&pool, &store, &admin()).await.unwrap();
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(server.await.unwrap().len(), 2);
}
