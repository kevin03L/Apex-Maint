//! Connecteur IA facultatif : configuration réservée à l'administrateur, clé chiffrée au repos,
//! appels sortants bornés et protégés contre le SSRF. Le modèle ne reçoit que ce que l'appelant
//! lui transmet, ne renvoie que du JSON et n'écrit jamais dans la base.

use crate::{
    documents::storage::FileStore,
    store::{self, Audit},
    Actor, MaintError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, SqlitePool};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Variable d'environnement qui remplace la clé enregistrée en base.
pub const KEY_ENV: &str = "APEX_MAINT_LLM_API_KEY";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_PROMPT_BYTES: usize = 200 * 1024;
const CALLS_PER_MINUTE: usize = 20;
/// Réglage serveur qui autorise le connecteur à joindre la machine ou le réseau local :
/// `true` pour tous, ou une liste d'hôtes et d'adresses séparés par des virgules.
pub const PRIVATE_ENV: &str = "APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Anthropic,
    Openai,
    Gemini,
    Compatible,
}

impl ProviderKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Openai => "openai",
            Self::Gemini => "gemini",
            Self::Compatible => "compatible",
        }
    }
    pub fn parse(value: &str) -> Result<Self, MaintError> {
        match value {
            "anthropic" => Ok(Self::Anthropic),
            "openai" => Ok(Self::Openai),
            "gemini" => Ok(Self::Gemini),
            "compatible" => Ok(Self::Compatible),
            _ => Err(MaintError::BadRequest("Fournisseur IA inconnu".into())),
        }
    }
    fn provider(self) -> &'static dyn LlmProvider {
        match self {
            Self::Anthropic => &Anthropic,
            Self::Openai => &OpenAi,
            Self::Gemini => &Gemini,
            Self::Compatible => &Compatible,
        }
    }
}

/// Échec d'un appel : le message est destiné à l'administrateur et ne contient jamais la clé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmError(pub String);

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn failure(message: impl Into<String>) -> LlmError {
    LlmError(message.into())
}

// ============================================================================
// FOURNISSEURS
// ============================================================================

/// Demande adressée au modèle.
pub struct Prompt<'a> {
    pub system: &'a str,
    pub user: &'a str,
    /// Schéma JSON de la réponse attendue.
    pub schema: &'a Value,
    pub max_tokens: u32,
    /// Repli vers un autre modèle en cas de refus, seulement s'il a été accepté.
    pub allow_fallback: bool,
}

pub struct HttpRequest {
    /// Chemin ajouté à l'URL de base.
    pub path: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
}

/// Contrat d'un fournisseur : construire la requête, extraire le texte de la réponse.
pub trait LlmProvider: Sync {
    fn default_base_url(&self) -> &'static str;
    fn request(&self, model: &str, key: Option<&str>, prompt: &Prompt<'_>) -> HttpRequest;
    fn extract(&self, response: &Value) -> Result<String, LlmError>;
}

struct Anthropic;
struct OpenAi;
struct Gemini;
struct Compatible;

/// Modèles qui acceptent le réglage d'effort et le repli côté serveur en cas de refus.
fn recent_claude(model: &str) -> bool {
    [
        "claude-opus-5",
        "claude-fable-5",
        "claude-sonnet-5-5",
        "claude-sonnet-5-6",
    ]
    .iter()
    .any(|prefix| model.starts_with(prefix))
}

impl LlmProvider for Anthropic {
    fn default_base_url(&self) -> &'static str {
        "https://api.anthropic.com"
    }
    fn request(&self, model: &str, key: Option<&str>, prompt: &Prompt<'_>) -> HttpRequest {
        let mut headers = vec![("anthropic-version", "2023-06-01".to_string())];
        if let Some(key) = key {
            headers.push(("x-api-key", key.to_string()));
        }
        let mut body = json!({
            "model": model,
            "max_tokens": prompt.max_tokens,
            "system": prompt.system,
            "messages": [{"role": "user", "content": prompt.user}],
            "output_config": {"format": {"type": "json_schema", "schema": prompt.schema}},
        });
        if recent_claude(model) {
            body["output_config"]["effort"] = json!("low");
            // Le repli confie la demande à un autre modèle, choisi par Anthropic.
            if prompt.allow_fallback {
                body["fallbacks"] = json!("default");
                headers.push(("anthropic-beta", "server-side-fallback-2026-07-01".into()));
            }
        }
        HttpRequest {
            path: "/v1/messages".into(),
            headers,
            body,
        }
    }
    fn extract(&self, response: &Value) -> Result<String, LlmError> {
        match response["stop_reason"].as_str() {
            Some("refusal") => return Err(failure("Le modèle a refusé la demande")),
            Some("max_tokens") => {
                return Err(failure("Réponse tronquée : augmentez la limite de jetons"))
            }
            Some("schema_enforcement_failed") => {
                return Err(failure("Le modèle n'a pas respecté le format demandé"))
            }
            _ => {}
        }
        let text: String = response["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect();
        non_empty(text)
    }
}

fn chat_messages(prompt: &Prompt<'_>) -> Value {
    json!([
        {"role": "system", "content": prompt.system},
        {"role": "user", "content": prompt.user},
    ])
}

fn bearer(key: Option<&str>) -> Vec<(&'static str, String)> {
    key.map(|k| vec![("authorization", format!("Bearer {k}"))])
        .unwrap_or_default()
}

fn extract_chat(response: &Value) -> Result<String, LlmError> {
    let choice = &response["choices"][0];
    if choice["finish_reason"] == "length" {
        return Err(failure("Réponse tronquée : augmentez la limite de jetons"));
    }
    if choice["message"]["refusal"].is_string() {
        return Err(failure("Le modèle a refusé la demande"));
    }
    non_empty(
        choice["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

impl LlmProvider for OpenAi {
    fn default_base_url(&self) -> &'static str {
        "https://api.openai.com/v1"
    }
    fn request(&self, model: &str, key: Option<&str>, prompt: &Prompt<'_>) -> HttpRequest {
        HttpRequest {
            path: "/chat/completions".into(),
            headers: bearer(key),
            body: json!({
                "model": model,
                "messages": chat_messages(prompt),
                "max_completion_tokens": prompt.max_tokens,
                "response_format": {"type": "json_schema", "json_schema": {
                    "name": "reponse", "strict": true, "schema": prompt.schema}},
            }),
        }
    }
    fn extract(&self, response: &Value) -> Result<String, LlmError> {
        extract_chat(response)
    }
}

impl LlmProvider for Compatible {
    fn default_base_url(&self) -> &'static str {
        "http://127.0.0.1:11434/v1"
    }
    fn request(&self, model: &str, key: Option<&str>, prompt: &Prompt<'_>) -> HttpRequest {
        let mut headers = bearer(key);
        // Azure OpenAI lit la clé dans cet en-tête ; les autres serveurs l'ignorent.
        if let Some(key) = key {
            headers.push(("api-key", key.to_string()));
        }
        let system = format!(
            "{}\nSchéma JSON de la réponse attendue : {}",
            prompt.system, prompt.schema
        );
        HttpRequest {
            path: "/chat/completions".into(),
            headers,
            body: json!({
                "model": model,
                "messages": [
                    {"role": "system", "content": system},
                    {"role": "user", "content": prompt.user},
                ],
                "max_tokens": prompt.max_tokens,
                "stream": false,
                "response_format": {"type": "json_object"},
                // Sans cela, un modèle à raisonnement (Ollama) consomme la limite de jetons en
                // réflexion et la réponse arrive tronquée.
                "reasoning_effort": "none",
            }),
        }
    }
    fn extract(&self, response: &Value) -> Result<String, LlmError> {
        extract_chat(response)
    }
}

impl LlmProvider for Gemini {
    fn default_base_url(&self) -> &'static str {
        "https://generativelanguage.googleapis.com/v1beta"
    }
    fn request(&self, model: &str, key: Option<&str>, prompt: &Prompt<'_>) -> HttpRequest {
        let system = format!(
            "{}\nSchéma JSON de la réponse attendue : {}",
            prompt.system, prompt.schema
        );
        HttpRequest {
            path: format!("/models/{model}:generateContent"),
            // La clé passe par un en-tête : une URL finit souvent dans les journaux.
            headers: key
                .map(|k| vec![("x-goog-api-key", k.to_string())])
                .unwrap_or_default(),
            body: json!({
                "systemInstruction": {"parts": [{"text": system}]},
                "contents": [{"role": "user", "parts": [{"text": prompt.user}]}],
                "generationConfig": {
                    "responseMimeType": "application/json",
                    "maxOutputTokens": prompt.max_tokens,
                },
            }),
        }
    }
    fn extract(&self, response: &Value) -> Result<String, LlmError> {
        let candidate = &response["candidates"][0];
        if candidate["finishReason"] == "MAX_TOKENS" {
            return Err(failure("Réponse tronquée : augmentez la limite de jetons"));
        }
        let text: String = candidate["content"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["thought"] != true)
            .filter_map(|part| part["text"].as_str())
            .collect();
        non_empty(text)
    }
}

fn non_empty(text: String) -> Result<String, LlmError> {
    if text.trim().is_empty() {
        Err(failure("Réponse vide du modèle"))
    } else {
        Ok(text)
    }
}

/// Lit l'objet JSON d'une réponse, avec ou sans bloc de code autour.
pub fn parse_json(text: &str) -> Result<Value, LlmError> {
    let text = text.trim();
    let text = text
        .strip_prefix("```")
        .map(|rest| rest.strip_prefix("json").unwrap_or(rest))
        .and_then(|rest| rest.strip_suffix("```"))
        .unwrap_or(text)
        .trim();
    match serde_json::from_str::<Value>(text) {
        Ok(value) if value.is_object() => Ok(value),
        _ => Err(failure(
            "Réponse du modèle non conforme (objet JSON attendu)",
        )),
    }
}

// ============================================================================
// ANTI-SSRF
// ============================================================================

/// Adresse IPv4 transportée dans une adresse IPv6 (mappée, NAT64 ou 6to4).
fn embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let segments = v6.segments();
    let o = v6.octets();
    if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return Some(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    if segments[0] == 0x2002 {
        return Some(Ipv4Addr::new(o[2], o[3], o[4], o[5]));
    }
    v6.to_ipv4_mapped()
}

/// Adresses jamais joignables : métadonnées des nuages (liaison locale), diffusion, etc.
fn forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.octets()[0] == 0
                // Plages réservées (240/4), protocoles IETF, bancs d'essai et documentation.
                || v4.octets()[0] >= 240
                || v4.octets()[..3] == [192, 0, 0]
                || (v4.octets()[0] == 198 && (v4.octets()[1] & 0xfe) == 18)
                || v4.is_documentation()
                || v4 == Ipv4Addr::new(100, 100, 100, 200)
                || v4 == Ipv4Addr::new(168, 63, 129, 16)
        }
        IpAddr::V6(v6) => {
            let segments = v6.segments();
            if let Some(v4) = embedded_ipv4(v6) {
                return forbidden_ip(IpAddr::V4(v4));
            }
            // Préfixe NAT64 local (RFC 8215) : la cible réelle ne se déduit pas de l'adresse.
            if segments[..3] == [0x64, 0xff9b, 1] {
                return true;
            }
            // Adresses « compatibles IPv4 », obsolètes.
            if segments[..6] == [0; 6] && !v6.is_loopback() {
                return true;
            }
            v6.is_unspecified()
                || v6.is_multicast()
                || (segments[0] & 0xffc0) == 0xfec0
                || (segments[0] == 0x2001 && segments[1] == 0x0db8)
                || (segments[0] & 0xffc0) == 0xfe80
                || (segments[0] == 0xfd00 && segments[1] == 0x0ec2)
        }
    }
}

/// Boucle locale, réseau privé ou partagé (RFC 6598) : joignables seulement si le serveur
/// l'autorise, et seuls cas où HTTP non chiffré est alors admis.
fn local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => match embedded_ipv4(v6) {
            Some(v4) => local_ip(IpAddr::V4(v4)),
            None => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00,
        },
    }
}

/// Ce que le serveur permet de joindre sur la machine ou le réseau local.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrivateNetworks {
    all: bool,
    hosts: Vec<String>,
}

fn bare(host: &str) -> String {
    host.trim()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

impl PrivateNetworks {
    pub fn parse(value: &str) -> Self {
        if ["true", "1", "oui"].contains(&value.trim().to_ascii_lowercase().as_str()) {
            return Self {
                all: true,
                hosts: Vec::new(),
            };
        }
        Self {
            all: false,
            hosts: value
                .split(',')
                .map(bare)
                .filter(|h| !h.is_empty())
                .collect(),
        }
    }
    fn configured() -> Self {
        // Les tests unitaires parlent à des serveurs factices sur la boucle locale.
        if cfg!(test) {
            return Self::parse("true");
        }
        Self::parse(&std::env::var(PRIVATE_ENV).unwrap_or_default())
    }
    fn allows(&self, host: &str, ip: IpAddr) -> bool {
        self.all
            || self
                .hosts
                .iter()
                .any(|h| *h == bare(host) || h.parse::<IpAddr>().is_ok_and(|a| a == ip))
    }
}

fn private_refused() -> String {
    format!("Réseau local non autorisé : définissez {PRIVATE_ENV} sur le serveur")
}
/// Contrôle la forme d'une URL de base saisie par l'administrateur.
pub fn parse_base_url(value: &str) -> Result<url::Url, MaintError> {
    let invalid = |reason: &str| MaintError::BadRequest(format!("URL de base invalide : {reason}"));
    let url = url::Url::parse(value.trim()).map_err(|_| invalid("format"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid("http ou https attendu"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("identifiants interdits dans l'URL"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid("ni paramètres ni ancre"));
    }
    let host = url.host_str().ok_or_else(|| invalid("hôte absent"))?;
    let name = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if ["metadata", "metadata.google.internal", "instance-data"].contains(&name.as_str()) {
        return Err(invalid("hôte de métadonnées interdit"));
    }
    if name.parse::<IpAddr>().is_ok_and(forbidden_ip) {
        return Err(invalid("adresse interdite"));
    }
    Ok(url)
}

/// Résout l'hôte et vérifie chaque adresse ; les adresses retenues sont ensuite imposées au
/// client HTTP, pour qu'une seconde résolution ne puisse pas en substituer d'autres.
async fn resolve(url: &url::Url, private: &PrivateNetworks) -> Result<Vec<SocketAddr>, LlmError> {
    let host = url
        .host_str()
        .ok_or_else(|| failure("Hôte absent"))?
        .trim_matches(['[', ']']);
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| failure("Hôte introuvable"))?
        .collect();
    if addrs.is_empty() {
        return Err(failure("Hôte introuvable"));
    }
    if addrs.iter().any(|a| forbidden_ip(a.ip())) {
        return Err(failure("Adresse interdite pour ce connecteur"));
    }
    if addrs
        .iter()
        .any(|a| local_ip(a.ip()) && !private.allows(host, a.ip()))
    {
        return Err(failure(private_refused()));
    }
    if url.scheme() == "http" && !addrs.iter().all(|a| local_ip(a.ip())) {
        return Err(failure(
            "HTTPS obligatoire hors de la machine et du réseau local",
        ));
    }
    Ok(addrs)
}

// ============================================================================
// CONFIGURATION
// ============================================================================

#[derive(Debug, Clone, FromRow)]
struct Row {
    enabled: bool,
    provider: String,
    model: String,
    base_url: String,
    api_key_enc: Option<String>,
    key_suffix: Option<String>,
    sample_rows: i64,
    anonymize: bool,
    allow_fallback: bool,
    timeout_seconds: i64,
    max_tokens: i64,
    updated_at: String,
}

async fn row(pool: &SqlitePool) -> Result<Row, MaintError> {
    Ok(sqlx::query_as("SELECT enabled,provider,model,base_url,api_key_enc,key_suffix,sample_rows,anonymize,allow_fallback,timeout_seconds,max_tokens,updated_at FROM llm_config WHERE id=1")
        .fetch_one(pool)
        .await?)
}

/// Hôte du serveur compatible auquel la clé d'environnement est destinée.
pub const KEY_HOST_ENV: &str = "APEX_MAINT_LLM_API_KEY_HOST";

/// La clé d'environnement ne part que chez un fournisseur officiel, ou vers l'hôte compatible
/// désigné sur le serveur : une URL saisie dans l'IHM ne peut pas la détourner.
fn env_key_allowed(provider: &str, base_url: &str, declared_host: &str) -> bool {
    if provider != ProviderKind::Compatible.as_str() {
        return true;
    }
    let declared = bare(declared_host);
    !declared.is_empty()
        && url::Url::parse(base_url)
            .ok()
            .and_then(|u| u.host_str().map(bare))
            .is_some_and(|host| host == declared)
}

fn env_key(provider: &str, base_url: &str) -> Option<String> {
    let declared = std::env::var(KEY_HOST_ENV).unwrap_or_default();
    std::env::var(KEY_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && env_key_allowed(provider, base_url, &declared))
}

/// Vue publiée à l'administrateur : la clé n'en sort jamais.
fn public(row: &Row, files: &FileStore) -> Value {
    let from_env = env_key(&row.provider, &row.base_url).is_some();
    // Clé secrète du serveur absente, remplacée ou abîmée : la clé d'API est à ressaisir.
    let unreadable = !from_env
        && row
            .api_key_enc
            .as_deref()
            .is_some_and(|secret| files.decrypt(secret).is_err());
    json!({
        "key_unreadable": unreadable,
        "allow_fallback": row.allow_fallback,
        "enabled": row.enabled,
        "provider": row.provider,
        "model": row.model,
        "base_url": row.base_url,
        "has_key": from_env || (row.api_key_enc.is_some() && !unreadable),
        "key_suffix": row.key_suffix,
        "key_from_env": from_env,
        "sample_rows": row.sample_rows,
        "anonymize": row.anonymize,
        "timeout_seconds": row.timeout_seconds,
        "max_tokens": row.max_tokens,
        "updated_at": row.updated_at,
    })
}

pub async fn get(pool: &SqlitePool, files: &FileStore, actor: &Actor) -> Result<Value, MaintError> {
    store::require_admin(actor)?;
    Ok(public(&row(pool).await?, files))
}

/// Ce qu'un utilisateur autorisé à importer doit savoir avant d'activer l'assistance.
pub async fn status(pool: &SqlitePool) -> Result<Value, MaintError> {
    let row = row(pool).await?;
    Ok(json!({
        "enabled": row.enabled,
        "provider": row.provider,
        "model": row.model,
        "sample_rows": row.sample_rows,
        "anonymize": row.anonymize,
    }))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    pub enabled: bool,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub base_url: String,
    /// Absente : la clé enregistrée est conservée.
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_key: bool,
    pub sample_rows: i64,
    pub anonymize: bool,
    #[serde(default)]
    pub allow_fallback: bool,
    pub timeout_seconds: i64,
    pub max_tokens: i64,
}

fn check_model(model: &str) -> Result<(), MaintError> {
    if model.len() > 128
        || model.contains("..")
        || !model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/-@".contains(c))
    {
        return Err(MaintError::BadRequest("Nom de modèle invalide".into()));
    }
    Ok(())
}

pub async fn save(
    pool: &SqlitePool,
    files: &FileStore,
    actor: &Actor,
    input: Save,
    ip: Option<&str>,
) -> Result<Value, MaintError> {
    store::require_admin(actor)?;
    let provider = ProviderKind::parse(&input.provider)?;
    let model = input.model.trim().to_string();
    check_model(&model)?;
    if provider == ProviderKind::Gemini && model.contains('/') {
        return Err(MaintError::BadRequest("Nom de modèle invalide".into()));
    }
    let base_url = if provider == ProviderKind::Compatible {
        let value = input.base_url.trim().trim_end_matches('/').to_string();
        if !value.is_empty() {
            let url = parse_base_url(&value)?;
            // Une adresse manifestement locale est signalée dès l'enregistrement ; les noms
            // sont contrôlés à chaque appel, après résolution.
            let host = bare(url.host_str().unwrap_or_default());
            let literal = host
                .parse::<IpAddr>()
                .ok()
                .or_else(|| (host == "localhost").then_some(IpAddr::V4(Ipv4Addr::LOCALHOST)));
            if literal
                .is_some_and(|ip| local_ip(ip) && !PrivateNetworks::configured().allows(&host, ip))
            {
                return Err(MaintError::BadRequest(private_refused()));
            }
        }
        value
    } else {
        String::new()
    };
    if !(0..=10).contains(&input.sample_rows)
        || !(5..=120).contains(&input.timeout_seconds)
        || !(256..=16000).contains(&input.max_tokens)
    {
        return Err(MaintError::BadRequest(
            "Échantillon, délai ou limite de jetons hors bornes".into(),
        ));
    }
    let before = row(pool).await?;
    // Une clé enregistrée ne suit pas un changement de destinataire : elle serait envoyée
    // à un serveur pour lequel elle n'a pas été confiée.
    let destination_changed = before.provider != provider.as_str() || before.base_url != base_url;
    let new_key = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty());
    if new_key.is_some_and(|k| k.len() > 512 || !k.chars().all(|c| c.is_ascii_graphic())) {
        return Err(MaintError::BadRequest("Clé d'API invalide".into()));
    }
    let (key_enc, suffix) = match new_key {
        Some(key) => (
            Some(files.encrypt(key)?),
            (key.len() >= 12).then(|| key[key.len() - 4..].to_string()),
        ),
        None if input.clear_key || destination_changed => (None, None),
        None => (before.api_key_enc.clone(), before.key_suffix.clone()),
    };
    let key_enc_readable = key_enc
        .as_deref()
        .is_some_and(|secret| files.decrypt(secret).is_ok());
    if input.enabled {
        if model.is_empty() {
            return Err(MaintError::BadRequest("Indiquez le nom du modèle".into()));
        }
        if provider == ProviderKind::Compatible && base_url.is_empty() {
            return Err(MaintError::BadRequest("Indiquez l'URL de base".into()));
        }
        if provider != ProviderKind::Compatible
            && !key_enc_readable
            && env_key(provider.as_str(), &base_url).is_none()
        {
            return Err(MaintError::BadRequest("Saisissez la clé d'API".into()));
        }
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE llm_config SET enabled=?,provider=?,model=?,base_url=?,api_key_enc=?,key_suffix=?,sample_rows=?,anonymize=?,allow_fallback=?,timeout_seconds=?,max_tokens=?,updated_at=?,updated_by_id=? WHERE id=1")
        .bind(input.enabled).bind(provider.as_str()).bind(&model).bind(&base_url).bind(&key_enc).bind(&suffix)
        .bind(input.sample_rows).bind(input.anonymize).bind(input.allow_fallback).bind(input.timeout_seconds).bind(input.max_tokens)
        .bind(store::now()).bind((!actor.user_id.is_empty()).then_some(&actor.user_id))
        .execute(&mut *tx).await?;
    let summary = |enabled: bool, provider: &str, model: &str, url: &str| json!({"enabled":enabled,"provider":provider,"model":model,"base_url":url});
    let mut after = summary(input.enabled, provider.as_str(), &model, &base_url);
    after["allow_fallback"] = json!(input.allow_fallback);
    after["key_changed"] =
        json!(new_key.is_some() || (before.api_key_enc.is_some() && key_enc.is_none()));
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "update",
            entity: "llm_config",
            entity_id: None,
            site_id: actor.site_id.as_deref(),
            before: Some(summary(
                before.enabled,
                &before.provider,
                &before.model,
                &before.base_url,
            )),
            after: Some(after),
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    get(pool, files, actor).await
}

// ============================================================================
// APPELS
// ============================================================================

/// Configuration prête à l'emploi : la clé n'existe en clair que le temps des appels.
pub struct Client {
    provider: ProviderKind,
    model: String,
    base_url: String,
    key: Option<String>,
    timeout: Duration,
    max_tokens: u32,
    allow_fallback: bool,
    private: PrivateNetworks,
    pub sample_rows: usize,
    pub anonymize: bool,
}

impl Client {
    pub fn label(&self) -> String {
        format!("{} · {}", self.provider.as_str(), self.model)
    }
}

/// Client construit à partir de la configuration enregistrée, activée ou non.
async fn client(pool: &SqlitePool, files: &FileStore) -> Result<(bool, Client), MaintError> {
    let row = row(pool).await?;
    let provider = ProviderKind::parse(&row.provider)?;
    let key = match env_key(&row.provider, &row.base_url) {
        Some(key) => Some(key),
        None => match &row.api_key_enc {
            // Illisible : le connecteur reste sans clé et l'import continue en mode local.
            Some(secret) => files.decrypt(secret).ok(),
            None => None,
        },
    };
    let base_url = if provider == ProviderKind::Compatible && !row.base_url.is_empty() {
        row.base_url
    } else {
        provider.provider().default_base_url().to_string()
    };
    Ok((
        row.enabled,
        Client {
            provider,
            model: row.model,
            base_url,
            key,
            timeout: Duration::from_secs(row.timeout_seconds as u64),
            max_tokens: row.max_tokens as u32,
            sample_rows: row.sample_rows as usize,
            anonymize: row.anonymize,
            allow_fallback: row.allow_fallback,
            private: PrivateNetworks::configured(),
        },
    ))
}

/// `None` si le connecteur est désactivé ou incomplet : l'appelant reste en mode local.
pub async fn active(pool: &SqlitePool, files: &FileStore) -> Result<Option<Client>, MaintError> {
    let (enabled, client) = client(pool, files).await?;
    let keyless = client.key.is_none() && client.provider != ProviderKind::Compatible;
    Ok((enabled && !client.model.is_empty() && !keyless).then_some(client))
}

static CALLS: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

fn take_slot() -> Result<(), LlmError> {
    let mut calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    calls.retain(|at| at.elapsed() < Duration::from_secs(60));
    if calls.len() >= CALLS_PER_MINUTE {
        return Err(failure("Trop d'appels IA : réessayez dans une minute"));
    }
    calls.push(Instant::now());
    Ok(())
}

/// Envoie une demande et renvoie l'objet JSON produit, à valider par l'appelant.
pub async fn complete_json(
    client: &Client,
    system: &str,
    user: &str,
    schema: &Value,
) -> Result<Value, LlmError> {
    if system.len() + user.len() > MAX_PROMPT_BYTES {
        return Err(failure("Demande trop volumineuse"));
    }
    take_slot()?;
    let provider = client.provider.provider();
    let request = provider.request(
        &client.model,
        client.key.as_deref(),
        &Prompt {
            system,
            user,
            schema,
            max_tokens: client.max_tokens,
            allow_fallback: client.allow_fallback,
        },
    );
    let base = parse_base_url(&client.base_url).map_err(|e| failure(e.to_string()))?;
    let call = async {
        let addrs = resolve(&base, &client.private).await?;
        let mut builder = reqwest::Client::builder()
            .timeout(client.timeout)
            .redirect(reqwest::redirect::Policy::none());
        // Les adresses vérifiées sont imposées : une seconde résolution (DNS rebinding) ne peut
        // pas en substituer d'autres. Un serveur choisi par l'administrateur est joint sans proxy.
        let host = base.host_str().unwrap_or_default().trim_matches(['[', ']']);
        builder = builder.resolve_to_addrs(host, &addrs);
        if client.provider == ProviderKind::Compatible {
            builder = builder.no_proxy();
        }
        let http = builder
            .build()
            .map_err(|_| failure("Client HTTP indisponible"))?;
        let url = format!("{}{}", client.base_url, request.path);
        let mut body = request.body;
        let (status, bytes) = loop {
            let mut message = http.post(&url).header("content-type", "application/json");
            for (name, value) in &request.headers {
                message = message.header(*name, value);
            }
            let mut response = message.body(body.to_string()).send().await.map_err(|e| {
                failure(if e.is_timeout() {
                    "Délai dépassé"
                } else {
                    "Connexion au fournisseur impossible"
                })
            })?;
            let status = response.status().as_u16();
            // Un serveur strict refuse le champ inconnu : une seule reprise sans lui.
            if matches!(status, 400 | 422)
                && client.provider == ProviderKind::Compatible
                && body
                    .as_object_mut()
                    .is_some_and(|b| b.remove("reasoning_effort").is_some())
            {
                continue;
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| failure("Réponse interrompue ou délai dépassé"))?
            {
                if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                    return Err(failure("Réponse trop volumineuse"));
                }
                bytes.extend_from_slice(&chunk);
            }
            break (status, bytes);
        };
        if !(200..300).contains(&status) {
            // Le corps d'erreur du fournisseur peut répéter la demande : il n'est pas relayé.
            return Err(failure(match status {
                401 | 403 => "Clé d'API refusée par le fournisseur".to_string(),
                404 => "Modèle ou adresse introuvable chez le fournisseur".to_string(),
                429 => "Quota ou débit dépassé chez le fournisseur".to_string(),
                300..=399 => "Redirection refusée : vérifiez l'URL de base".to_string(),
                _ => format!("Le fournisseur a répondu {status}"),
            }));
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| failure("Réponse illisible du fournisseur"))?;
        parse_json(&provider.extract(&value)?)
    };
    let result = tokio::time::timeout(client.timeout + Duration::from_secs(1), call)
        .await
        .unwrap_or_else(|_| Err(failure("Délai dépassé")));
    if let Err(error) = &result {
        tracing::warn!("Appel IA ({}) en échec : {error}", client.label());
    }
    result
}

/// Essai de la configuration enregistrée.
pub async fn test(
    pool: &SqlitePool,
    files: &FileStore,
    actor: &Actor,
) -> Result<Value, MaintError> {
    store::require_admin(actor)?;
    let (_, client) = client(pool, files).await?;
    if client.model.is_empty() {
        return Err(MaintError::BadRequest("Indiquez le nom du modèle".into()));
    }
    let schema = json!({"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"],"additionalProperties":false});
    let start = Instant::now();
    let result = complete_json(
        &client,
        "Tu vérifies une connexion. Réponds uniquement en JSON.",
        "Réponds {\"ok\": true}.",
        &schema,
    )
    .await;
    let latency = start.elapsed().as_millis() as u64;
    Ok(match result {
        Ok(_) => json!({"ok":true,"latency_ms":latency,"message":"Connexion réussie"}),
        Err(e) => json!({"ok":false,"latency_ms":latency,"message":e.0}),
    })
}

#[cfg(test)]
#[path = "llm_tests.rs"]
mod tests;
