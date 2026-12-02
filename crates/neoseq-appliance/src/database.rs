//! The embedded PostgreSQL cluster: initialization, startup, and shutdown.

use crate::{
    Result, invalid,
    process::{
        capped_deadline, child_has_exited, force_kill, remaining, send_signal, successful,
        wait_until,
    },
};
use std::{
    fs,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const POSTGRES_MAJOR: &str = "18";
pub(crate) const POSTGRES_USER: &str = "neoseq";
pub(crate) const POSTGRES_DATABASE: &str = "neoseq";
pub(crate) const POSTGRES_DATA_DIR: &str = "/var/lib/neoseq/postgres/data";
pub(crate) const LEGACY_POSTGRES_DATA_DIR: &str = "/var/lib/neoseq/postgres/17/data";
pub(crate) const POSTGRES_SOCKET_DIR: &str = "/run/neoseq/postgres";

const STARTUP_POLL_INTERVAL: Duration = Duration::from_millis(250);
const POSTGRES_CTL_GRACE: Duration = Duration::from_secs(18);
const POSTGRES_SIGNAL_GRACE: Duration = Duration::from_secs(5);

/// The local Unix-socket URL of the embedded application database.
pub(crate) fn embedded_url() -> String {
    format!("postgresql:///{POSTGRES_DATABASE}?host={POSTGRES_SOCKET_DIR}&user={POSTGRES_USER}")
}

/// Prepares the data directory: migrates the legacy location, checks the
/// format marker against this image, and creates an empty cluster when none
/// exists.
pub(crate) async fn initialize() -> Result<()> {
    migrate_legacy_data(
        Path::new(POSTGRES_DATA_DIR),
        Path::new(LEGACY_POSTGRES_DATA_DIR),
    )?;
    fs::create_dir_all(POSTGRES_SOCKET_DIR)?;
    let pgdata = Path::new(POSTGRES_DATA_DIR);
    let version_file = pgdata.join("PG_VERSION");
    if version_file.exists() {
        let found = fs::read_to_string(&version_file)?.trim().to_owned();
        if found != POSTGRES_MAJOR {
            return Err(invalid(format!(
                "PostgreSQL data major {found} cannot run with image major {POSTGRES_MAJOR}"
            ))
            .into());
        }
        return Ok(());
    }
    if pgdata.exists() && fs::read_dir(pgdata)?.next().is_some() {
        return Err(invalid(format!(
            "PostgreSQL data directory {} is non-empty but has no PG_VERSION",
            pgdata.display()
        ))
        .into());
    }
    fs::create_dir_all(pgdata)?;
    let mut command = Command::new("initdb");
    command
        .arg("-D")
        .arg(pgdata)
        .args([
            "--encoding=UTF8",
            "--locale=C",
            &format!("--username={POSTGRES_USER}"),
            "--auth-local=trust",
            "--auth-host=scram-sha-256",
            "--data-checksums",
        ])
        .kill_on_drop(true);
    successful(&mut command, "initdb").await
}

pub(crate) fn migrate_legacy_data(current: &Path, legacy: &Path) -> Result<()> {
    match (current.exists(), legacy.exists()) {
        (true, true) => Err(invalid(format!(
            "PostgreSQL data exists at both {} and {}; resolve the ambiguity before starting",
            current.display(),
            legacy.display()
        ))
        .into()),
        (false, true) => {
            fs::rename(legacy, current)?;
            eprintln!(
                "component=appliance level=info message=postgres-data-migrated from={} to={}",
                legacy.display(),
                current.display()
            );
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Starts PostgreSQL on its Unix socket only and waits until it accepts
/// connections.
pub(crate) async fn start(slot: &mut Option<Child>) -> Result<()> {
    let child = slot.insert(
        Command::new("postgres")
            .arg("-D")
            .arg(POSTGRES_DATA_DIR)
            .arg("-c")
            .arg("listen_addresses=")
            .arg("-c")
            .arg(format!("unix_socket_directories={POSTGRES_SOCKET_DIR}"))
            .arg("-c")
            .arg("unix_socket_permissions=0700")
            .stdin(Stdio::null())
            .spawn()?,
    );
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(invalid(format!("PostgreSQL exited during startup with {status}")).into());
        }
        let mut command = Command::new("pg_isready");
        command
            .arg("-h")
            .arg(POSTGRES_SOCKET_DIR)
            .args(["-U", POSTGRES_USER, "-d", "postgres", "-q"])
            .kill_on_drop(true);
        if command.status().await?.success() {
            return Ok(());
        }
        sleep(STARTUP_POLL_INTERVAL).await;
    }
}

/// Creates the application database on first start.
pub(crate) async fn ensure_database() -> Result<()> {
    let mut inspect = Command::new("psql");
    inspect
        .arg("-h")
        .arg(POSTGRES_SOCKET_DIR)
        .args(["-U", POSTGRES_USER, "-d", "postgres", "-tAc"])
        .arg(format!(
            "SELECT 1 FROM pg_database WHERE datname = '{POSTGRES_DATABASE}'"
        ))
        .kill_on_drop(true);
    let output = inspect.output().await?;
    if !output.status.success() {
        return Err(invalid("could not inspect the embedded PostgreSQL cluster").into());
    }
    if String::from_utf8(output.stdout)?.trim() != "1" {
        let mut create = Command::new("createdb");
        create
            .arg("-h")
            .arg(POSTGRES_SOCKET_DIR)
            .args(["-U", POSTGRES_USER, POSTGRES_DATABASE])
            .kill_on_drop(true);
        successful(&mut create, "create Neoseq database").await?;
    }
    Ok(())
}

/// Fast shutdown through `pg_ctl`, then SIGINT, then a forced kill, all
/// within `global_deadline`.
pub(crate) async fn stop(slot: &mut Option<Child>, global_deadline: Instant) {
    let Some(mut postgres) = slot.take() else {
        return;
    };
    if child_has_exited(&mut postgres, "postgres") {
        return;
    }

    let control_deadline = capped_deadline(global_deadline, POSTGRES_CTL_GRACE);
    let timeout_seconds = POSTGRES_CTL_GRACE.as_secs().to_string();
    let mut command = Command::new("pg_ctl");
    command
        .arg("-D")
        .arg(POSTGRES_DATA_DIR)
        .args(["-m", "fast", "-t", &timeout_seconds, "-w", "stop"])
        .kill_on_drop(true);
    let stopped = match timeout(remaining(control_deadline), command.status()).await {
        Ok(Ok(status)) if status.success() => {
            wait_until(&mut postgres, control_deadline, "postgres").await
        }
        _ => false,
    };
    if stopped {
        return;
    }

    eprintln!("component=appliance level=warn message=postgres-fast-stop-failed");
    if let Some(pid) = postgres.id() {
        send_signal(pid, libc::SIGINT);
    }
    if wait_until(
        &mut postgres,
        capped_deadline(global_deadline, POSTGRES_SIGNAL_GRACE),
        "postgres",
    )
    .await
    {
        return;
    }
    force_kill(postgres, "postgres", global_deadline).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn embedded_url_names_the_local_socket_user_and_database() {
        assert_eq!(
            embedded_url(),
            "postgresql:///neoseq?host=/run/neoseq/postgres&user=neoseq"
        );
    }

    #[test]
    fn migrates_only_the_unambiguous_legacy_postgres_directory() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "neoseq-appliance-postgres-migration-{}-{nonce}",
            std::process::id(),
        ));
        let current = root.join("data");
        let legacy = root.join("17/data");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("PG_VERSION"), "17\n").unwrap();

        migrate_legacy_data(&current, &legacy).unwrap();
        assert_eq!(
            fs::read_to_string(current.join("PG_VERSION")).unwrap(),
            "17\n"
        );
        assert!(!legacy.exists());

        fs::create_dir_all(&legacy).unwrap();
        assert!(migrate_legacy_data(&current, &legacy).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
