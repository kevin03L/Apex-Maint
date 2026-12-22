//! Envoi des e-mails contre un serveur SMTP éphémère local : authentification, encodage,
//! gabarits, refus TLS et absence de secret dans les journaux.
#[allow(dead_code)]
mod common;

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use common::{free_port, Server, Settings};
use mail_parser::{Message, MessageParser};
use serde_json::{json, Value};

const SMTP_USER: &str = "maint@example.test";
const SMTP_PASSWORD: &str = "Smtp-Secret-é42";
const ADMIN_PASSWORD: &str = "Admin-courriel123";
const PUBLIC_URL: &str = "https://maint.example.test";

// ============================================================================
// SERVEUR SMTP DE TEST
// ============================================================================

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Texte clair, AUTH PLAIN/LOGIN annoncé.
    Clear,
    /// STARTTLS annoncé, certificat autosigné.
    StartTls,
    /// TLS dès la connexion, certificat autosigné.
    Tls,
}

#[derive(Default)]
struct Journal {
    /// Couples (identifiant, mot de passe) reçus par AUTH.
    credentials: Vec<(String, String)>,
    /// Messages acceptés, octets bruts.
    messages: Vec<Vec<u8>>,
    /// Commandes reçues en clair (verbe seul).
    verbs: Vec<String>,
    /// Résultat de chaque négociation TLS.
    tls_handshakes: Vec<bool>,
}

struct Smtp {
    port: u16,
    journal: Arc<Mutex<Journal>>,
    /// Autorité de test qui a signé le certificat du serveur.
    ca_pem: String,
}

impl Smtp {
    fn start(mode: Mode) -> Self {
        let port = free_port();
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let journal = Arc::new(Mutex::new(Journal::default()));
        let shared = journal.clone();
        let (tls, ca_pem) = server_tls();
        // Le fil d'écoute disparaît avec le processus de test.
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let journal = shared.clone();
                let tls = tls.clone();
                std::thread::spawn(move || {
                    let _ = serve(socket, mode, tls, &journal);
                });
            }
        });
        Self {
            port,
            journal,
            ca_pem,
        }
    }

    fn journal(&self) -> std::sync::MutexGuard<'_, Journal> {
        self.journal.lock().unwrap()
    }
}

/// Autorité privée de test et certificat serveur qu'elle signe pour 127.0.0.1.
fn server_tls() -> (Arc<rustls::ServerConfig>, String) {
    use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa};
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut authority = CertificateParams::new(Vec::<String>::new()).unwrap();
    authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    authority
        .distinguished_name
        .push(DnType::CommonName, "Autorité de test Apex");
    authority.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    let authority = authority.self_signed(&ca_key).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let mut leaf = CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let leaf = leaf.signed_by(&key, &authority, &ca_key).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![leaf.der().clone()],
        rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
    )
    .unwrap();
    (Arc::new(config), authority.pem())
}

/// Négocie TLS et note si le client a accepté le certificat ; renvoie alors le canal chiffré.
fn handshake(
    mut socket: TcpStream,
    config: Arc<rustls::ServerConfig>,
    journal: &Mutex<Journal>,
) -> std::io::Result<Option<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>> {
    let mut tls = rustls::ServerConnection::new(config).unwrap();
    let mut accepted = true;
    while accepted && tls.is_handshaking() {
        accepted = tls.complete_io(&mut socket).is_ok_and(|io| io != (0, 0));
    }
    journal.lock().unwrap().tls_handshakes.push(accepted);
    Ok(accepted.then(|| rustls::StreamOwned::new(tls, socket)))
}

fn serve(
    socket: TcpStream,
    mode: Mode,
    config: Arc<rustls::ServerConfig>,
    journal: &Mutex<Journal>,
) -> std::io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    if mode == Mode::Tls {
        if let Some(stream) = handshake(socket, config, journal)? {
            dialogue(&mut BufReader::new(stream), mode, true, journal)?;
        }
        return Ok(());
    }
    let mut reader = BufReader::new(socket);
    if dialogue(&mut reader, mode, true, journal)? {
        if let Some(stream) = handshake(reader.into_inner(), config, journal)? {
            // Après STARTTLS, le client recommence le dialogue sans nouvel accueil.
            dialogue(&mut BufReader::new(stream), Mode::Clear, false, journal)?;
        }
    }
    Ok(())
}

/// Échange SMTP sur un canal ; vrai quand le client demande à passer en TLS.
fn dialogue<S: Read + Write>(
    reader: &mut BufReader<S>,
    mode: Mode,
    greet: bool,
    journal: &Mutex<Journal>,
) -> std::io::Result<bool> {
    fn read_line<S: Read>(reader: &mut BufReader<S>) -> std::io::Result<Option<String>> {
        let mut line = String::new();
        Ok((reader.read_line(&mut line)? > 0).then_some(line))
    }
    fn send<S: Read + Write>(reader: &mut BufReader<S>, data: &[u8]) -> std::io::Result<()> {
        reader.get_mut().write_all(data)?;
        reader.get_mut().flush()
    }
    let decode = |v: &str| {
        String::from_utf8(STANDARD.decode(v.trim()).unwrap_or_default()).unwrap_or_default()
    };
    if greet {
        send(reader, b"220 local.test ESMTP\r\n")?;
    }
    while let Some(line) = read_line(reader)? {
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or_default().to_ascii_uppercase();
        journal.lock().unwrap().verbs.push(verb.clone());
        match verb.as_str() {
            "EHLO" => {
                let extension = if mode == Mode::StartTls {
                    "STARTTLS"
                } else {
                    "AUTH PLAIN LOGIN"
                };
                let reply = format!("250-local.test\r\n250-8BITMIME\r\n250 {extension}\r\n");
                send(reader, reply.as_bytes())?;
            }
            "STARTTLS" => {
                send(reader, b"220 pret\r\n")?;
                return Ok(true);
            }
            "AUTH" => {
                let mechanism = words.next().unwrap_or_default().to_ascii_uppercase();
                let initial = words.next().map(str::to_owned);
                let (user, password) = if mechanism == "PLAIN" {
                    let value = match initial {
                        Some(v) => v,
                        None => {
                            send(reader, b"334 \r\n")?;
                            read_line(reader)?.unwrap_or_default()
                        }
                    };
                    let decoded = decode(&value);
                    let mut parts = decoded.split('\0').skip(1);
                    (
                        parts.next().unwrap_or_default().to_owned(),
                        parts.next().unwrap_or_default().to_owned(),
                    )
                } else {
                    send(reader, b"334 VXNlcm5hbWU6\r\n")?;
                    let user = decode(&read_line(reader)?.unwrap_or_default());
                    send(reader, b"334 UGFzc3dvcmQ6\r\n")?;
                    (user, decode(&read_line(reader)?.unwrap_or_default()))
                };
                let ok = user == SMTP_USER && password == SMTP_PASSWORD;
                journal.lock().unwrap().credentials.push((user, password));
                send(
                    reader,
                    if ok {
                        b"235 2.7.0 authentifie\r\n"
                    } else {
                        b"535 5.7.8 identifiants refuses\r\n"
                    },
                )?;
            }
            "DATA" => {
                send(reader, b"354 contenu\r\n")?;
                let mut message = Vec::new();
                while let Some(line) = read_line(reader)? {
                    if line == ".\r\n" {
                        break;
                    }
                    // Transparence SMTP : un point de tête est doublé par le client.
                    message.extend_from_slice(line.strip_prefix('.').unwrap_or(&line).as_bytes());
                }
                journal.lock().unwrap().messages.push(message);
                send(reader, b"250 recu\r\n")?;
            }
            "QUIT" => {
                send(reader, b"221 termine\r\n")?;
                break;
            }
            _ => send(reader, b"250 ok\r\n")?,
        }
    }
    Ok(false)
}

// ============================================================================
// OUTILS
// ============================================================================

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

fn session(s: &Server, name: &str, password: &str) -> String {
    common::login(s, name, password).0
}

/// Instance de démonstration, administrateur renouvelé et doté d'une adresse, SMTP configuré.
fn setup(name: &str, smtp: &Smtp, security: &str, password: &str) -> (Server, String) {
    setup_with(name, smtp, security, password, &[])
}

fn setup_with(
    name: &str,
    smtp: &Smtp,
    security: &str,
    password: &str,
    envs: &[(&str, &str)],
) -> (Server, String) {
    let mut settings = Settings::new();
    settings.demo = true;
    let s = Server::start_with_env(name, settings, envs);
    let admin = session(&s, "admin", "admin123");
    call(
        &s,
        &admin,
        "POST",
        "/api/auth/password",
        Some(json!({"current_password":"admin123","new_password":ADMIN_PASSWORD})),
        204,
    );
    let me = call(&s, &admin, "GET", "/api/auth/me", None, 200);
    let id = me["user"]["id"].as_str().unwrap();
    call(
        &s,
        &admin,
        "PATCH",
        &format!("/api/users/{id}"),
        Some(json!({"email":"admin@example.test"})),
        200,
    );
    call(
        &s,
        &admin,
        "PUT",
        "/api/settings/general",
        Some(json!({"public_base_url":PUBLIC_URL})),
        200,
    );
    call(
        &s,
        &admin,
        "PUT",
        "/api/settings/smtp",
        Some(json!({
            "host":"127.0.0.1", "port":smtp.port, "security":security,
            "username":SMTP_USER, "password":password,
            "from_address":"maint@example.test", "from_name":"GMAO Étanchéité", "enabled":true
        })),
        200,
    );
    (s, admin)
}

/// Attend le traitement de la file ; le redémarrage évite les 30 s entre deux passages.
fn processed(s: &mut Server, cookie: &str, event: &str) -> Value {
    s.restart();
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let outbox = call(s, cookie, "GET", "/api/settings/smtp/outbox", None, 200);
        if let Some(item) = outbox["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["event"] == event && i["attempts"].as_i64().unwrap() > 0)
        {
            return item.clone();
        }
        assert!(
            Instant::now() < deadline,
            "file non traitée : {outbox}\n{}",
            s.logs()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn parse(raw: &[u8]) -> Message<'_> {
    let headers_end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    assert!(
        raw[..headers_end].is_ascii(),
        "en-têtes non encodés : {}",
        String::from_utf8_lossy(raw)
    );
    MessageParser::default()
        .parse(raw)
        .expect("message analysable")
}

fn stored_bodies(s: &Server) -> Vec<(String, String, String)> {
    use sqlx::Connection;
    let file = s.dir().join("data").join("apex-maint.db");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut conn = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new().filename(file),
        )
        .await
        .unwrap();
        sqlx::query_as("SELECT event,body_text,body_html FROM outbox_emails ORDER BY rowid")
            .fetch_all(&mut conn)
            .await
            .unwrap()
    })
}

fn assert_no_secret(s: &Server, secrets: &[&str]) {
    let logs = format!("{}{}", s.logs(), common::read_log_dir(s.dir()));
    for secret in secrets {
        assert!(!logs.contains(secret), "secret présent dans les journaux");
    }
}

// ============================================================================
// TESTS
// ============================================================================

#[test]
fn reinitialisation_authentifiee_de_bout_en_bout() {
    let smtp = Smtp::start(Mode::Clear);
    let (mut s, admin) = setup("smtp-reset", &smtp, "none", SMTP_PASSWORD);
    let r = s.session_call(
        "POST",
        "/api/auth/password-reset/request",
        None,
        Some(&json!({"identifier":"admin@example.test"})),
    );
    assert_eq!(r.status, 202, "{}", r.text());
    let item = processed(&mut s, &admin, "password_reset");
    assert_eq!(item["status"], "sent", "{item}");

    let raw = smtp.journal().messages.last().unwrap().clone();
    assert!(smtp
        .journal()
        .credentials
        .iter()
        .all(|(u, p)| u == SMTP_USER && p == SMTP_PASSWORD));
    assert!(!smtp.journal().credentials.is_empty());
    let message = parse(&raw);
    assert_eq!(
        message.subject(),
        Some("Réinitialisation de votre mot de passe")
    );
    let from = message.from().unwrap().first().unwrap();
    assert_eq!(from.name(), Some("GMAO Étanchéité"));
    assert_eq!(from.address(), Some("maint@example.test"));
    assert_eq!(
        message.to().unwrap().first().unwrap().address(),
        Some("admin@example.test")
    );
    let text = message.body_text(0).unwrap().replace("\r\n", "\n");
    assert!(
        text.contains("Ce lien est valable 30 minutes et ne peut être utilisé qu'une fois."),
        "{text}"
    );
    let prefix = format!("{PUBLIC_URL}/#/reinitialiser?jeton=");
    let link = text
        .lines()
        .find(|l| l.starts_with(&prefix))
        .expect("lien de réinitialisation")
        .trim();
    let token = &link[prefix.len()..];
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
    let html = message.body_html(0).unwrap();
    assert!(html.contains(&format!("<a href=\"{link}\">Ouvrir dans Apex Maint</a>")));
    assert!(html.contains("qu&#39;une fois"), "{html}");

    // Le jeton ne reste pas en clair dans la file une fois le message parti.
    for (event, plain, html) in stored_bodies(&s) {
        assert_eq!(event, "password_reset");
        assert!(plain.is_empty() && html.is_empty());
    }

    let new_password = "Nouveau-mot-de-passe-7";
    let r = s.session_call(
        "POST",
        "/api/auth/password-reset/confirm",
        None,
        Some(&json!({"token":token,"new_password":new_password})),
    );
    assert_eq!(r.status, 204, "{}", r.text());
    let old = s.session_call(
        "POST",
        "/api/auth/login",
        None,
        Some(&json!({"username":"admin","password":ADMIN_PASSWORD})),
    );
    assert_eq!(old.status, 401, "{}", old.text());
    session(&s, "admin", new_password);
    assert_no_secret(&s, &[SMTP_PASSWORD, token, new_password, ADMIN_PASSWORD]);
}

#[test]
fn notification_d_affectation_et_gabarit_de_test_avec_accents() {
    let smtp = Smtp::start(Mode::Clear);
    let (mut s, admin) = setup("smtp-affectation", &smtp, "none", SMTP_PASSWORD);
    let users = call(&s, &admin, "GET", "/api/users", None, 200);
    let users = users
        .as_array()
        .or_else(|| users["items"].as_array())
        .unwrap();
    let technician = users
        .iter()
        .find(|u| u["username"] == "technicien")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &s,
        &admin,
        "PATCH",
        &format!("/api/users/{technician}"),
        Some(json!({"email":"technicien@example.test"})),
        200,
    );
    let manager = session(&s, "responsable", "demo1234");
    let equipment = common::create_equipment(&s, &manager, "SMTP-01", "Presse à injecter");
    // Titre long : impose le repli de l'en-tête encodé sur plusieurs lignes.
    let title = "Étanchéité « défaillante » de la pompe n°3 : contrôler les garnitures, \
                 le corps et l'arbre près du réducteur <zone côté rivière>";
    let intervention = call(
        &s,
        &manager,
        "POST",
        "/api/interventions",
        Some(
            json!({"title":title,"type":"corrective","equipment_id":equipment,"technician_ids":[technician]}),
        ),
        201,
    );
    let item = processed(&mut s, &admin, "intervention_assigned");
    assert_eq!(item["status"], "sent", "{item}");
    let raw = smtp.journal().messages.last().unwrap().clone();
    let message = parse(&raw);
    let subject = format!("Intervention affectée : {title}");
    assert_eq!(message.subject(), Some(subject.as_str()));
    assert_eq!(
        message.to().unwrap().first().unwrap().address(),
        Some("technicien@example.test")
    );
    let link = format!(
        "{PUBLIC_URL}/#/interventions/{}",
        intervention["id"].as_str().unwrap()
    );
    let text = message.body_text(0).unwrap().replace("\r\n", "\n");
    assert!(text.starts_with(&subject), "{text}");
    assert!(text.contains(&link), "{text}");
    let html = message.body_html(0).unwrap();
    assert!(html.contains("&lt;zone côté rivière&gt;"), "{html}");
    assert!(!html.contains("<zone"), "{html}");
    assert!(html.contains(&format!("href=\"{link}\"")), "{html}");

    // E-mail de test : aucun lien vide dans le gabarit.
    call(&s, &admin, "POST", "/api/settings/smtp/test", None, 202);
    let item = processed(&mut s, &admin, "test");
    assert_eq!(item["status"], "sent", "{item}");
    let raw = smtp.journal().messages.last().unwrap().clone();
    let message = parse(&raw);
    assert_eq!(message.subject(), Some("Test Apex Maint"));
    let html = message.body_html(0).unwrap();
    assert!(
        html.contains("La configuration SMTP permet l&#39;envoi d&#39;e-mails."),
        "{html}"
    );
    assert!(!html.contains("<a "), "{html}");
    assert_no_secret(&s, &[SMTP_PASSWORD]);
}

/// Échec attendu : message conservé pour un nouvel essai, erreur générique, aucun secret.
fn assert_clean_failure(s: &mut Server, admin: &str, password: &str) {
    call(s, admin, "POST", "/api/settings/smtp/test", None, 202);
    let item = processed(s, admin, "test");
    assert_eq!(item["status"], "pending", "{item}");
    assert_eq!(item["attempts"], 1, "{item}");
    assert_eq!(item["sent_at"], Value::Null);
    assert_eq!(
        item["last_error"],
        "Échec de l'envoi SMTP ; vérifiez la connexion et les paramètres"
    );
    assert_no_secret(s, &[password, SMTP_PASSWORD]);
}

#[test]
fn mauvais_mot_de_passe_smtp_erreur_propre() {
    let smtp = Smtp::start(Mode::Clear);
    let wrong = "Mauvais-Secret-999";
    let (mut s, admin) = setup("smtp-auth-refusee", &smtp, "none", wrong);
    assert_clean_failure(&mut s, &admin, wrong);
    let journal = smtp.journal();
    assert!(journal.credentials.iter().any(|(_, p)| p == wrong));
    assert!(journal.messages.is_empty());
    assert!(!journal.verbs.iter().any(|v| v == "MAIL"));
}

#[test]
fn certificat_non_reconnu_refuse_avant_authentification() {
    for (name, mode, security) in [
        ("smtp-starttls", Mode::StartTls, "starttls"),
        ("smtp-tls", Mode::Tls, "tls"),
    ] {
        let smtp = Smtp::start(mode);
        let (mut s, admin) = setup(name, &smtp, security, SMTP_PASSWORD);
        assert_clean_failure(&mut s, &admin, SMTP_PASSWORD);
        let journal = smtp.journal();
        assert!(!journal.tls_handshakes.is_empty(), "{security}");
        assert!(journal.tls_handshakes.iter().all(|ok| !ok), "{security}");
        assert!(journal.credentials.is_empty() && journal.messages.is_empty());
    }
}

#[test]
fn starttls_exige_aucun_repli_en_clair() {
    let smtp = Smtp::start(Mode::Clear);
    let (mut s, admin) = setup("smtp-sans-starttls", &smtp, "starttls", SMTP_PASSWORD);
    assert_clean_failure(&mut s, &admin, SMTP_PASSWORD);
    let journal = smtp.journal();
    assert!(journal.verbs.iter().any(|v| v == "EHLO"));
    assert!(!journal.verbs.iter().any(|v| v == "AUTH" || v == "MAIL"));
    assert!(journal.credentials.is_empty());
}

#[test]
fn autorite_d_entreprise_configuree_acceptee_en_starttls_et_en_tls() {
    for (name, mode, security) in [
        ("smtp-ca-starttls", Mode::StartTls, "starttls"),
        ("smtp-ca-tls", Mode::Tls, "tls"),
    ] {
        let smtp = Smtp::start(mode);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("autorite.pem");
        std::fs::write(&file, &smtp.ca_pem).unwrap();
        let (mut s, admin) = setup_with(
            name,
            &smtp,
            security,
            SMTP_PASSWORD,
            &[("APEX_MAINT_SMTP_CA_CERT", file.to_str().unwrap())],
        );
        call(&s, &admin, "POST", "/api/settings/smtp/test", None, 202);
        let item = processed(&mut s, &admin, "test");
        assert_eq!(item["status"], "sent", "{security} : {item}\n{}", s.logs());
        let journal = smtp.journal();
        assert!(journal.tls_handshakes.iter().any(|ok| *ok), "{security}");
        assert_eq!(journal.messages.len(), 1, "{security}");
        assert_eq!(journal.credentials[0].1, SMTP_PASSWORD);
    }
}

#[test]
fn autorite_etrangere_ou_fichier_inutilisable_refuses() {
    let smtp = Smtp::start(Mode::Tls);
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("autre.pem");
    std::fs::write(&other, server_tls().1).unwrap();
    let (mut s, admin) = setup_with(
        "smtp-ca-etrangere",
        &smtp,
        "tls",
        SMTP_PASSWORD,
        &[("APEX_MAINT_SMTP_CA_CERT", other.to_str().unwrap())],
    );
    assert_clean_failure(&mut s, &admin, SMTP_PASSWORD);
    assert!(smtp.journal().tls_handshakes.iter().all(|ok| !ok));
    assert!(smtp.journal().credentials.is_empty());

    // Fichier absent : aucun envoi, même vers un serveur en clair, et la cause est journalisée.
    let clear = Smtp::start(Mode::StartTls);
    let missing = dir.path().join("absent.pem");
    let (mut s, admin) = setup_with(
        "smtp-ca-absente",
        &clear,
        "starttls",
        SMTP_PASSWORD,
        &[("APEX_MAINT_SMTP_CA_CERT", missing.to_str().unwrap())],
    );
    call(&s, &admin, "POST", "/api/settings/smtp/test", None, 202);
    s.restart();
    let deadline = Instant::now() + Duration::from_secs(45);
    while !format!("{}{}", s.logs(), common::read_log_dir(s.dir())).contains("inutilisable") {
        assert!(Instant::now() < deadline, "{}", s.logs());
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(clear.journal().messages.is_empty());
}
