//! Protection contre les requêtes volontairement lentes (« slowloris ») : délai de lecture des
//! en-têtes, puis débit minimal pour le corps.

use axum::{body::Body, extract::Request, middleware::Next, response::Response};
use axum_server::{Address, Server};
use futures_util::StreamExt;
use hyper_util::rt::TokioTimer;
use std::time::Duration;
use tokio::time::Instant;

/// Délai d'envoi complet des en-têtes, et attente entre deux requêtes d'une même connexion.
const HEADER_SECONDS: u64 = 20;
/// Silence maximal pendant l'envoi d'un corps.
const BODY_IDLE: Duration = Duration::from_secs(30);
/// Durée accordée à tout corps, prolongée à mesure qu'il arrive au débit minimal ; c'est aussi la
/// plus grande avance qu'une rafale permet d'accumuler.
const BODY_GRACE: Duration = Duration::from_secs(60);
/// Débit minimal d'un envoi (octets par seconde) : très en dessous d'un réseau mobile faible.
const BODY_MIN_RATE: u64 = 4096;

fn header_timeout() -> Duration {
    // Surcharge réservée aux binaires de test/debug ; ignorée en production optimisée.
    let seconds = cfg!(debug_assertions)
        .then(|| std::env::var("APEX_MAINT_TEST_HEADER_SECONDS").ok())
        .flatten()
        .and_then(|s| s.parse().ok())
        .filter(|n| (1..=HEADER_SECONDS).contains(n))
        .unwrap_or(HEADER_SECONDS);
    Duration::from_secs(seconds)
}

/// HTTP/1.1 seulement : la détection automatique du protocole attend les premiers octets sans
/// aucun délai.
pub fn proteger<A: Address, Acc>(server: Server<A, Acc>) -> Server<A, Acc> {
    let mut server = server.http1_only();
    server
        .http_builder()
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(header_timeout());
    server
}

/// Interrompt un corps silencieux ou envoyé sous le débit minimal.
fn borner(body: Body, idle: Duration, grace: Duration, rate: u64) -> Body {
    let state = Some((body.into_data_stream(), Instant::now() + grace));
    Body::from_stream(futures_util::stream::unfold(
        state,
        move |state| async move {
            let (mut stream, allowed) = state?;
            let deadline = allowed.min(Instant::now() + idle);
            match tokio::time::timeout_at(deadline, stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    let earned = Duration::from_millis(chunk.len() as u64 * 1000 / rate);
                    let allowed = (allowed + earned).min(Instant::now() + grace);
                    Some((Ok(chunk), Some((stream, allowed))))
                }
                Ok(Some(Err(e))) => Some((Err(e), None)),
                Ok(None) => None,
                Err(_) => Some((
                    Err(axum::Error::new(std::io::Error::from(
                        std::io::ErrorKind::TimedOut,
                    ))),
                    None,
                )),
            }
        },
    ))
}

pub async fn corps(request: Request, next: Next) -> Response {
    use axum::body::HttpBody;
    // Sans corps, la requête est transmise telle quelle.
    if request.body().is_end_stream() {
        return next.run(request).await;
    }
    next.run(request.map(|body| borner(body, BODY_IDLE, BODY_GRACE, BODY_MIN_RATE)))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Bytes};

    /// Corps de `parts` morceaux de `size` octets, un toutes les `every`.
    fn goutte(parts: usize, size: usize, every: Duration) -> Body {
        Body::from_stream(futures_util::stream::unfold(0, move |i| async move {
            if i == parts {
                return None;
            }
            tokio::time::sleep(every).await;
            Some((
                Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; size])),
                i + 1,
            ))
        }))
    }

    async fn lire(body: Body) -> Result<usize, axum::Error> {
        to_bytes(
            borner(body, BODY_IDLE, BODY_GRACE, BODY_MIN_RATE),
            usize::MAX,
        )
        .await
        .map(|b| b.len())
    }

    #[tokio::test(start_paused = true)]
    async fn corps_lent_interrompu_et_envoi_normal_complet() {
        // Un octet toutes les 10 s : jamais 30 s de silence, mais loin du débit minimal.
        assert!(lire(goutte(100, 1, Duration::from_secs(10))).await.is_err());
        // Une rafale n'achète pas des minutes de goutte-à-goutte.
        let rafale = Body::from_stream(futures_util::stream::unfold(0, |i| async move {
            if i == 20 {
                return None;
            }
            if i > 0 {
                tokio::time::sleep(Duration::from_secs(29)).await;
            }
            let size = if i == 0 { 2 << 20 } else { 1 };
            Some((
                Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; size])),
                i + 1,
            ))
        }));
        assert!(lire(rafale).await.is_err());
        // Silence total au-delà du délai.
        assert!(lire(goutte(1, 1, Duration::from_secs(31))).await.is_err());
        // 8 Kio par seconde pendant dix minutes : accepté bien au-delà du délai de grâce.
        assert_eq!(
            lire(goutte(600, 8192, Duration::from_secs(1)))
                .await
                .unwrap(),
            600 * 8192
        );
    }
}
