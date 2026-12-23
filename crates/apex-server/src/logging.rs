//! Journalisation : sortie standard et fichiers journaliers avec rotation.

use std::{io::IsTerminal, path::Path};

use apex_config::AppConfig;
use tracing_appender::{non_blocking::WorkerGuard, rolling};
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

/// Préfixe des fichiers journaux : `apex-maint.AAAA-MM-JJ.log`.
pub const LOG_FILE_PREFIX: &str = "apex-maint";

/// Fichier où sont consignées les erreurs survenues avant l'initialisation des journaux
/// (configuration illisible...), pour que l'utilitaire desktop puisse les afficher.
pub const STARTUP_ERROR_FILE: &str = "apex-maint-startup.log";

/// Initialise la journalisation. `RUST_LOG` prime sur le niveau configuré.
/// Le garde renvoyé doit rester vivant jusqu'à l'arrêt (vidage des fichiers).
pub fn init(cfg: &AppConfig, log_dir: &Path) -> Result<Option<WorkerGuard>, String> {
    let level = cfg.logging.level.trim();
    let directive = format!(
        "apex_maint={level},apex_server={level},apex_core={level},apex_config={level},warn"
    );
    let filter =
        || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&directive));

    let stdout_layer = fmt::layer()
        .with_ansi(std::io::stdout().is_terminal())
        .with_filter(filter());

    if !cfg.logging.file_enabled {
        tracing_subscriber::registry()
            .with(stdout_layer)
            .try_init()
            .map_err(|e| e.to_string())?;
        journaliser_paniques();
        return Ok(None);
    }

    std::fs::create_dir_all(log_dir).map_err(|e| {
        format!(
            "création du dossier de journaux « {} » impossible : {e}",
            log_dir.display()
        )
    })?;
    let appender = rolling::Builder::new()
        .rotation(rolling::Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .filename_suffix("log")
        .build(log_dir)
        .map_err(|e| {
            format!(
                "ouverture des journaux dans « {} » impossible : {e}",
                log_dir.display()
            )
        })?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_writer(writer)
        .with_filter(filter());

    tracing_subscriber::registry()
        .with(stdout_layer)
        .with(file_layer)
        .try_init()
        .map_err(|e| e.to_string())?;
    journaliser_paniques();
    Ok(Some(guard))
}

/// Les paniques partent sinon sur la seule sortie d'erreur, perdue en service.
fn journaliser_paniques() {
    let precedent = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("Panique : {info}");
        precedent(info);
    }));
}

/// Exécute une itération de tâche de fond : une panique est signalée (voir ci-dessus) sans
/// arrêter la boucle qui l'appelle.
pub async fn survivre(tache: &str, iteration: impl std::future::Future<Output = ()>) {
    use futures_util::FutureExt;
    if std::panic::AssertUnwindSafe(iteration)
        .catch_unwind()
        .await
        .is_err()
    {
        tracing::error!("Tâche de fond « {tache} » interrompue ; reprise au prochain cycle");
    }
}

/// Consigne une erreur de démarrage hors du système de journaux. L'affichage en console est
/// laissé à l'appelant (`main`), qui reçoit la même erreur.
pub fn startup_error(log_dir: &Path, message: &str) {
    let line = format!(
        "{} ERREUR {}\n",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        message.replace('\n', " | ")
    );
    if std::fs::create_dir_all(log_dir).is_ok() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_dir.join(STARTUP_ERROR_FILE))
        {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn une_panique_n_arrete_pas_la_boucle_de_fond() {
        let mut passages = 0;
        for tour in 0..3 {
            super::survivre("essai", async {
                passages += 1;
                assert!(tour != 1, "panique volontaire du deuxième tour");
            })
            .await;
        }
        assert_eq!(passages, 3);
    }
}
