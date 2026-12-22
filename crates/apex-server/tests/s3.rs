//! Stockage S3 contre un serveur local en pur Rust (s3s + s3s-fs), signature SigV4 vérifiée.
//! Ne remplace pas un essai sur un vrai MinIO (`integration_minio`, ignoré, dans apex-core).
#[allow(dead_code)]
mod common;

use std::path::{Path, PathBuf};

use common::{free_port, Server, Settings, TempDir};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder as ConnBuilder,
};
use s3s::{auth::SimpleAuth, service::S3ServiceBuilder};
use serde_json::{json, Value};

const ACCESS_KEY: &str = "compte-essai";
const SECRET_KEY: &str = "secret-s3-jamais-retourne";
const BUCKET: &str = "documents";

/// Serveur S3 éphémère ; il s'arrête à la destruction du moteur asynchrone.
struct S3 {
    port: u16,
    _runtime: tokio::runtime::Runtime,
    root: TempDir,
}

impl S3 {
    fn start(name: &str) -> Self {
        let root = TempDir::new(name);
        std::fs::create_dir(root.path.join(BUCKET)).unwrap();
        let mut builder =
            S3ServiceBuilder::new(s3s_fs::FileSystem::new(&root.path).expect("racine S3"));
        builder.set_auth(SimpleAuth::from_single(ACCESS_KEY, SECRET_KEY));
        let service = builder.build();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let port = free_port();
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind(("127.0.0.1", port)))
            .unwrap();
        runtime.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let service = service.clone();
                tokio::spawn(async move {
                    let _ = ConnBuilder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(socket), service)
                        .await;
                });
            }
        });
        Self {
            port,
            _runtime: runtime,
            root,
        }
    }

    fn objects(&self) -> Vec<PathBuf> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.push(path);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root.path.join(BUCKET), &mut out);
        out
    }

    fn backend(&self, label: &str, secret: &str) -> Value {
        json!({
            "kind":"s3", "label":label, "secret":secret,
            "config":{
                "endpoint":format!("http://127.0.0.1:{}", self.port), "region":"us-east-1",
                "bucket":BUCKET, "access_key_id":ACCESS_KEY, "path_style":true, "prefix":"maint"
            }
        })
    }
}

fn call(
    s: &Server,
    cookie: &str,
    method: &str,
    path: &str,
    input: Option<Value>,
    status: u16,
) -> Value {
    let r = s.session_call(method, path, Some(cookie), input.as_ref());
    assert_eq!(r.status, status, "{method} {path} : {}", r.text());
    if r.body.is_empty() {
        Value::Null
    } else {
        r.json()
    }
}

fn attach(s: &Server, cookie: &str, equipment: &str, data: &[u8]) -> Value {
    let mut payload = Vec::new();
    for (name, value) in [
        ("entity_type", "equipment"),
        ("entity_id", equipment),
        ("title", "Notice"),
        ("category", "notice"),
    ] {
        payload.extend_from_slice(format!("--apex-boundary\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    payload.extend_from_slice(b"--apex-boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"notice.pdf\"\r\nContent-Type: application/octet-stream\r\n\r\n");
    payload.extend_from_slice(data);
    payload.extend_from_slice(b"\r\n--apex-boundary--\r\n");
    let r = common::request_bytes(
        s.port(),
        "POST",
        "/api/documents",
        None,
        &payload,
        &[
            ("Cookie", cookie),
            (
                "Content-Type",
                "multipart/form-data; boundary=apex-boundary",
            ),
        ],
    )
    .unwrap();
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()
}

#[test]
fn stockage_s3_local_ecriture_lecture_suppression_et_signature() {
    let s3 = S3::start("s3-local");
    let mut settings = Settings::new();
    settings.demo = true;
    let s = Server::start_with("s3-serveur", settings);
    let (admin, _) = common::admin(&s);
    let (manager, _) = common::login(&s, "responsable", "demo1234");

    // Demande anonyme refusée : le serveur de test contrôle bien les droits.
    let anonymous =
        common::request(s3.port, "GET", &format!("/{BUCKET}/maint/x"), None, None).unwrap();
    assert_eq!(anonymous.status, 403, "{}", anonymous.text());

    let storage = |label: &str, secret: &str| {
        let created = call(
            &s,
            &admin,
            "POST",
            "/api/settings/storage",
            Some(s3.backend(label, secret)),
            201,
        );
        assert!(!created.to_string().contains(secret));
        created["id"].as_str().unwrap().to_owned()
    };
    let probe = |id: &str| {
        call(
            &s,
            &admin,
            "POST",
            &format!("/api/settings/storage/{id}/test"),
            None,
            200,
        )
    };

    // Mauvaise clé secrète : signature rejetée, erreur générique, rien d'écrit.
    let wrong = storage("Mauvaise clé", "autre-secret-errone");
    let result = probe(&wrong);
    assert_eq!(result["ok"], false, "{result}");
    assert!(!result.to_string().contains("autre-secret-errone"));
    call(
        &s,
        &admin,
        "POST",
        &format!("/api/settings/storage/{wrong}/activate"),
        None,
        503,
    );
    assert!(s3.objects().is_empty());

    // Écriture, relecture et suppression du témoin.
    let good = storage("S3 local", SECRET_KEY);
    let result = probe(&good);
    assert_eq!(result["ok"], true, "{result}\n{}", s.logs());
    assert!(s3.objects().is_empty(), "témoin non supprimé");
    call(
        &s,
        &admin,
        "POST",
        &format!("/api/settings/storage/{good}/activate"),
        None,
        204,
    );

    // Document plus grand qu'une part (8 Mio) : envoi en plusieurs parties signées.
    let equipment = common::create_equipment(&s, &manager, "S3-01", "Presse");
    let mut content = vec![b' '; 9 * 1024 * 1024];
    content[..9].copy_from_slice(b"%PDF-1.7\n");
    let end = content.len() - 5;
    content[end..].copy_from_slice(b"%%EOF");
    let document = attach(&s, &manager, &equipment, &content);
    let id = document["id"].as_str().unwrap();
    let objects = s3.objects();
    assert_eq!(objects.len(), 1, "{objects:?}");
    assert!(objects[0].starts_with(s3.root.path.join(BUCKET).join("maint")));
    assert_eq!(std::fs::read(&objects[0]).unwrap(), content);
    let download = s.session_call(
        "GET",
        &format!("/api/documents/{id}/download"),
        Some(&manager),
        None,
    );
    assert_eq!(download.status, 200, "{}", download.text());
    assert!(download.body == content, "contenu relu différent");

    let logs = format!("{}{}", s.logs(), common::read_log_dir(s.dir()));
    assert!(!logs.contains(SECRET_KEY));
}
