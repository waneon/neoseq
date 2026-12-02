//! Lifecycle controller for the all-in-one appliance image.
//!
//! `serve` supervises PostgreSQL, the synchronization server, and ingress;
//! `health` probes the public readiness contract; `backup` and `restore`
//! maintain the database. Each concern has its own module.

mod backup;
mod config;
mod database;
mod identity;
mod ingress;
mod process;
mod supervisor;

use config::{Database, RestoreConfig, ServeConfig};
use std::{env, error::Error, io, path::PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn main() {
    if let Err(error) = run() {
        eprintln!("component=appliance level=error message={error:?}");
        std::process::exit(1);
    }
}

enum Operation {
    Serve,
    Health,
    Backup(PathBuf),
    Restore(PathBuf),
}

fn run() -> Result<()> {
    let mut arguments = env::args().skip(1);
    let command = arguments.next().unwrap_or_else(|| "serve".into());
    let operation = match command.as_str() {
        "serve" => Operation::Serve,
        "health" => Operation::Health,
        "backup" => {
            Operation::Backup(required_argument(&mut arguments, "backup destination")?.into())
        }
        "restore" => Operation::Restore(required_argument(&mut arguments, "backup source")?.into()),
        _ => {
            return Err(invalid(
                "usage: neoseq-appliance [serve|health|backup <path>|restore <path>]",
            )
            .into());
        }
    };
    no_more_arguments(arguments)?;
    if let Operation::Restore(source) = &operation {
        backup::validate_restore_source(source)?;
    }

    // Process credentials must be changed before Tokio creates worker threads.
    // Exec'd health and backup commands drop privileges without touching a live
    // database's ownership or rewriting account files.
    identity::enter(matches!(
        operation,
        Operation::Serve | Operation::Restore(_)
    ))?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            match operation {
                Operation::Serve => supervisor::serve(ServeConfig::from_environment()?).await,
                Operation::Health => ingress::health().await,
                Operation::Backup(destination) => {
                    backup::backup(Database::from_environment()?, &destination).await
                }
                Operation::Restore(source) => {
                    backup::restore(RestoreConfig::from_environment()?, &source).await
                }
            }
        })
}

fn required_argument(
    arguments: &mut impl Iterator<Item = String>,
    description: &str,
) -> Result<String> {
    arguments
        .next()
        .ok_or_else(|| invalid(format!("missing {description}")).into())
}

fn no_more_arguments(mut arguments: impl Iterator<Item = String>) -> Result<()> {
    if arguments.next().is_some() {
        Err(invalid("unexpected command arguments").into())
    } else {
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
