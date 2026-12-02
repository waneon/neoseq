//! The `serve` lifecycle: start the stack in dependency order, wait for a
//! signal or an unexpected exit, then stop it in reverse order.

use crate::{
    Result,
    config::{Database, ServeConfig},
    database, ingress, invalid,
    process::{check_startup_child, terminate},
};
use std::{
    io,
    process::{ExitStatus, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const STARTUP_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Shorter than the container runtime's 60-second stop grace.
pub(crate) const SHUTDOWN_BUDGET: Duration = Duration::from_secs(50);
const PROCESS_GRACE: Duration = Duration::from_secs(8);

#[derive(Default)]
struct Children {
    postgres: Option<Child>,
    server: Option<Child>,
    ingress: Option<Child>,
}

enum Event {
    Shutdown,
    Exited(&'static str, ExitStatus),
    WaitFailed(&'static str, io::Error),
}

pub(crate) async fn serve(config: ServeConfig) -> Result<()> {
    ingress::prepare_runtime()?;
    let mut children = Children::default();
    let startup = match timeout(
        config.startup_timeout,
        start(&config.database, &mut children),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err(invalid("timed out starting the appliance").into()),
    };
    if let Err(error) = startup {
        shutdown(&mut children).await;
        return Err(error);
    }

    eprintln!("component=appliance level=info message=ready");
    match wait_for_event(&mut children).await {
        Event::Shutdown => {
            eprintln!("component=appliance level=info message=shutdown-requested");
            shutdown(&mut children).await;
            Ok(())
        }
        Event::Exited(component, status) => {
            eprintln!(
                "component=appliance level=error message=child-exited child={component} status={status}"
            );
            shutdown(&mut children).await;
            Err(invalid(format!("child {component} exited unexpectedly")).into())
        }
        Event::WaitFailed(component, error) => {
            shutdown(&mut children).await;
            Err(io::Error::new(
                error.kind(),
                format!("could not wait for {component}: {error}"),
            )
            .into())
        }
    }
}

/// Database, then server once `/readyz` answers, then ingress once the
/// public listener does. Each wait fails fast if an earlier child exits.
async fn start(database: &Database, children: &mut Children) -> Result<()> {
    if database == &Database::Embedded {
        database::initialize().await?;
        database::start(&mut children.postgres).await?;
        database::ensure_database().await?;
    }

    children.server = Some(
        Command::new("neoseq-server")
            .env("DATABASE_URL", database.url())
            .env("NEOSEQ_BIND", format!("127.0.0.1:{}", ingress::SERVER_PORT))
            .stdin(Stdio::null())
            .spawn()?,
    );
    loop {
        check_startup_child(&mut children.server, "server")?;
        check_startup_child(&mut children.postgres, "postgres")?;
        if ingress::server_ready().await {
            break;
        }
        sleep(STARTUP_POLL_INTERVAL).await;
    }

    children.ingress = Some(ingress::spawn()?);
    loop {
        check_startup_child(&mut children.ingress, "ingress")?;
        check_startup_child(&mut children.server, "server")?;
        check_startup_child(&mut children.postgres, "postgres")?;
        if ingress::public_ready().await {
            return Ok(());
        }
        sleep(STARTUP_POLL_INTERVAL).await;
    }
}

async fn wait_for_event(children: &mut Children) -> Event {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        let mut interrupt = signal(SignalKind::interrupt()).expect("install SIGINT handler");
        tokio::select! {
            _ = terminate.recv() => Event::Shutdown,
            _ = interrupt.recv() => Event::Shutdown,
            result = wait_optional(&mut children.ingress) => child_event("ingress", result),
            result = wait_optional(&mut children.server) => child_event("server", result),
            result = wait_optional(&mut children.postgres) => child_event("postgres", result),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = children;
        let _ = tokio::signal::ctrl_c().await;
        Event::Shutdown
    }
}

fn child_event(component: &'static str, result: io::Result<ExitStatus>) -> Event {
    match result {
        Ok(status) => Event::Exited(component, status),
        Err(error) => Event::WaitFailed(component, error),
    }
}

async fn wait_optional(child: &mut Option<Child>) -> io::Result<ExitStatus> {
    match child {
        Some(child) => child.wait().await,
        None => std::future::pending().await,
    }
}

/// Removes ingress, lets the server drain, then stops PostgreSQL, all within
/// one budget.
async fn shutdown(children: &mut Children) {
    let deadline = Instant::now() + SHUTDOWN_BUDGET;
    terminate(
        &mut children.ingress,
        libc::SIGTERM,
        "ingress",
        PROCESS_GRACE,
        deadline,
    )
    .await;
    terminate(
        &mut children.server,
        libc::SIGTERM,
        "server",
        PROCESS_GRACE,
        deadline,
    )
    .await;
    database::stop(&mut children.postgres, deadline).await;
}
