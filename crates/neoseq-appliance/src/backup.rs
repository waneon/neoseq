//! Logical backup and offline restore.

use crate::{
    Result,
    config::{Database, RestoreConfig, optional},
    database::{
        self, LEGACY_POSTGRES_DATA_DIR, POSTGRES_DATA_DIR, POSTGRES_DATABASE, POSTGRES_SOCKET_DIR,
        POSTGRES_USER,
    },
    ingress, invalid,
    process::successful,
    supervisor::SHUTDOWN_BUDGET,
};
use std::{fs, path::Path, time::Instant};
use tokio::{process::Command, time::timeout};

const RESTORE_CONFIRMATION: &str = "replace-neoseq-data";

/// Writes a custom-format dump beside `destination` and renames it into place
/// only once complete.
pub(crate) async fn backup(database: Database, destination: &Path) -> Result<()> {
    if destination.exists() {
        return Err(invalid(format!(
            "backup destination already exists: {}",
            destination.display()
        ))
        .into());
    }
    let temporary = destination.with_extension(format!(
        "{}.partial",
        destination
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("dump")
    ));
    if temporary.exists() {
        fs::remove_file(&temporary)?;
    }
    let result = successful(
        Command::new("pg_dump")
            .args(["--format=custom", "--no-owner", "--file"])
            .arg(&temporary)
            .arg(database.url()),
        "database backup",
    )
    .await;
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    fs::rename(&temporary, destination)?;
    eprintln!(
        "component=appliance level=info message=backup-complete path={}",
        destination.display()
    );
    Ok(())
}

/// Checked before privileges are dropped: restore is destructive, needs an
/// explicit confirmation, and cannot run beside a serving cluster.
pub(crate) fn validate_restore_source(source: &Path) -> Result<()> {
    if optional("NEOSEQ_RESTORE_CONFIRM").as_deref() != Some(RESTORE_CONFIRMATION) {
        return Err(invalid(format!(
            "set NEOSEQ_RESTORE_CONFIRM={RESTORE_CONFIRMATION} for destructive restore"
        ))
        .into());
    }
    if !source.is_file() {
        return Err(invalid(format!("backup does not exist: {}", source.display())).into());
    }
    if [POSTGRES_DATA_DIR, LEGACY_POSTGRES_DATA_DIR]
        .iter()
        .any(|directory| Path::new(directory).join("postmaster.pid").exists())
    {
        return Err(invalid("restore requires a stopped PostgreSQL cluster").into());
    }
    Ok(())
}

/// Replaces the embedded database with `source`, using the same bounded
/// database startup and shutdown as `serve`.
pub(crate) async fn restore(config: RestoreConfig, source: &Path) -> Result<()> {
    ingress::prepare_runtime()?;
    let mut postgres = None;
    let startup = match timeout(config.startup_timeout, async {
        database::initialize().await?;
        database::start(&mut postgres).await
    })
    .await
    {
        Ok(result) => result,
        Err(_) => Err(invalid("timed out starting PostgreSQL for restore").into()),
    };
    if let Err(error) = startup {
        database::stop(&mut postgres, Instant::now() + SHUTDOWN_BUDGET).await;
        return Err(error);
    }

    let restore_result = async {
        successful(
            Command::new("dropdb")
                .arg("-h")
                .arg(POSTGRES_SOCKET_DIR)
                .args([
                    "-U",
                    POSTGRES_USER,
                    "--if-exists",
                    "--force",
                    POSTGRES_DATABASE,
                ]),
            "drop database for restore",
        )
        .await?;
        successful(
            Command::new("createdb")
                .arg("-h")
                .arg(POSTGRES_SOCKET_DIR)
                .args(["-U", POSTGRES_USER, POSTGRES_DATABASE]),
            "create database for restore",
        )
        .await?;
        successful(
            Command::new("pg_restore")
                .args(["--exit-on-error", "--no-owner", "--dbname"])
                .arg(database::embedded_url())
                .arg(source),
            "database restore",
        )
        .await
    }
    .await;

    database::stop(&mut postgres, Instant::now() + SHUTDOWN_BUDGET).await;
    restore_result?;
    eprintln!("component=appliance level=info message=restore-complete");
    Ok(())
}
