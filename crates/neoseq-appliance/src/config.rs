//! Configuration read from the container environment.

use crate::{Result, database, invalid};
use std::{env, fs, io, path::Path, time::Duration};

/// Exactly one of `DATABASE_URL_FILE` or `DATABASE_URL` selects an external
/// database; neither means the appliance owns embedded PostgreSQL.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Database {
    Embedded,
    External(String),
}

impl Database {
    pub(crate) fn from_environment() -> Result<Self> {
        let direct_url = optional("DATABASE_URL");
        let url_file = optional("DATABASE_URL_FILE");
        match (direct_url, url_file) {
            (Some(_), Some(_)) => {
                Err(invalid("DATABASE_URL and DATABASE_URL_FILE are mutually exclusive").into())
            }
            (Some(url), None) => Ok(Self::External(url)),
            (None, Some(path)) => Ok(Self::External(read_secret(
                Path::new(&path),
                "DATABASE_URL_FILE",
            )?)),
            (None, None) => Ok(Self::Embedded),
        }
    }

    pub(crate) fn url(&self) -> String {
        match self {
            Self::Embedded => database::embedded_url(),
            Self::External(url) => url.clone(),
        }
    }
}

pub(crate) struct ServeConfig {
    pub(crate) database: Database,
    pub(crate) startup_timeout: Duration,
}

impl ServeConfig {
    pub(crate) fn from_environment() -> Result<Self> {
        Ok(Self {
            database: Database::from_environment()?,
            startup_timeout: startup_timeout_from_environment()?,
        })
    }
}

pub(crate) struct RestoreConfig {
    pub(crate) startup_timeout: Duration,
}

impl RestoreConfig {
    pub(crate) fn from_environment() -> Result<Self> {
        if matches!(Database::from_environment()?, Database::External(_)) {
            return Err(invalid("restore is supported only for embedded PostgreSQL").into());
        }
        Ok(Self {
            startup_timeout: startup_timeout_from_environment()?,
        })
    }
}

fn startup_timeout_from_environment() -> Result<Duration> {
    let seconds = env::var("NEOSEQ_STARTUP_TIMEOUT_SECONDS")
        .unwrap_or_else(|_| "60".into())
        .parse::<u64>()
        .map_err(|_| invalid("NEOSEQ_STARTUP_TIMEOUT_SECONDS must be an integer"))?;
    if seconds == 0 || seconds > 3_600 {
        return Err(invalid("NEOSEQ_STARTUP_TIMEOUT_SECONDS must be between 1 and 3600").into());
    }
    Ok(Duration::from_secs(seconds))
}

pub(crate) fn optional(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

fn read_secret(path: &Path, name: &str) -> Result<String> {
    let mut value = fs::read_to_string(path)
        .map_err(|error| io::Error::new(error.kind(), format!("could not read {name}: {error}")))?;
    if value.ends_with("\r\n") {
        value.truncate(value.len() - 2);
    } else if value.ends_with('\n') {
        value.truncate(value.len() - 1);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static ENVIRONMENT: Mutex<()> = Mutex::new(());
    const VARIABLES: &[&str] = &[
        "DATABASE_URL",
        "DATABASE_URL_FILE",
        "NEOSEQ_STARTUP_TIMEOUT_SECONDS",
        "NEOSEQ_RESTORE_CONFIRM",
    ];

    fn environment() -> MutexGuard<'static, ()> {
        let guard = ENVIRONMENT.lock().unwrap();
        for name in VARIABLES {
            // SAFETY: tests serialize all access to these process environment keys.
            unsafe { env::remove_var(name) };
        }
        guard
    }

    fn set(name: &str, value: &str) {
        // SAFETY: tests serialize all access to these process environment keys.
        unsafe { env::set_var(name, value) };
    }

    #[test]
    fn database_defaults_to_embedded() {
        let _guard = environment();
        assert_eq!(Database::from_environment().unwrap(), Database::Embedded);
    }

    #[test]
    fn database_url_selects_external_database() {
        let _guard = environment();
        set("DATABASE_URL", "postgresql://database.example/neoseq");
        assert_eq!(
            Database::from_environment().unwrap(),
            Database::External("postgresql://database.example/neoseq".into())
        );
    }

    #[test]
    fn database_url_file_selects_external_database() {
        let _guard = environment();
        let path = env::temp_dir().join(format!(
            "neoseq-appliance-database-url-{}",
            std::process::id()
        ));
        fs::write(&path, "postgresql://database.example/neoseq\n").unwrap();
        set("DATABASE_URL_FILE", path.to_str().unwrap());
        assert_eq!(
            Database::from_environment().unwrap(),
            Database::External("postgresql://database.example/neoseq".into())
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn database_url_sources_are_mutually_exclusive() {
        let _guard = environment();
        set("DATABASE_URL", "postgresql:///neoseq");
        set("DATABASE_URL_FILE", "/run/secrets/database-url");
        assert!(Database::from_environment().is_err());
    }

    #[test]
    fn startup_timeout_is_bounded() {
        let _guard = environment();
        set("NEOSEQ_STARTUP_TIMEOUT_SECONDS", "0");
        assert!(ServeConfig::from_environment().is_err());
        set("NEOSEQ_STARTUP_TIMEOUT_SECONDS", "3601");
        assert!(ServeConfig::from_environment().is_err());
        set("NEOSEQ_STARTUP_TIMEOUT_SECONDS", "75");
        assert_eq!(
            ServeConfig::from_environment().unwrap().startup_timeout,
            Duration::from_secs(75)
        );
    }

    #[test]
    fn restore_rejects_external_database_configuration() {
        let _guard = environment();
        set("DATABASE_URL", "postgresql:///neoseq");
        assert!(RestoreConfig::from_environment().is_err());
    }
}
