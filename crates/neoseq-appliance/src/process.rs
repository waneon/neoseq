//! Bounded child-process control shared by supervision and maintenance.

use crate::{Result, invalid};
use std::time::{Duration, Instant};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const FORCED_REAP_GRACE: Duration = Duration::from_secs(2);

/// Runs a maintenance command to completion and fails unless it succeeds.
pub(crate) async fn successful(command: &mut Command, operation: &str) -> Result<()> {
    let status = command.status().await?;
    if status.success() {
        Ok(())
    } else {
        Err(invalid(format!("{operation} failed with {status}")).into())
    }
}

/// Fails if a component that should still be starting has already exited.
pub(crate) fn check_startup_child(child: &mut Option<Child>, component: &str) -> Result<()> {
    if let Some(child) = child
        && let Some(status) = child.try_wait()?
    {
        return Err(invalid(format!("{component} exited during startup with {status}")).into());
    }
    Ok(())
}

/// Signals a child, waits up to `grace` (never past `global_deadline`), then
/// kills it.
pub(crate) async fn terminate(
    slot: &mut Option<Child>,
    signal: i32,
    component: &str,
    grace: Duration,
    global_deadline: Instant,
) {
    let Some(mut child) = slot.take() else {
        return;
    };
    if child_has_exited(&mut child, component) {
        return;
    }
    if let Some(pid) = child.id() {
        send_signal(pid, signal);
    }
    if wait_until(
        &mut child,
        capped_deadline(global_deadline, grace),
        component,
    )
    .await
    {
        return;
    }
    force_kill(child, component, global_deadline).await;
}

pub(crate) fn child_has_exited(child: &mut Child, component: &str) -> bool {
    match child.try_wait() {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(error) => {
            eprintln!(
                "component=appliance level=warn message=child-status-failed child={component} error={error}"
            );
            false
        }
    }
}

pub(crate) async fn wait_until(child: &mut Child, deadline: Instant, component: &str) -> bool {
    if child_has_exited(child, component) {
        return true;
    }
    match timeout(remaining(deadline), child.wait()).await {
        Ok(Ok(_)) => true,
        Ok(Err(error)) => {
            eprintln!(
                "component=appliance level=warn message=child-wait-failed child={component} error={error}"
            );
            false
        }
        Err(_) => false,
    }
}

pub(crate) async fn force_kill(mut child: Child, component: &str, global_deadline: Instant) {
    eprintln!("component=appliance level=warn message=forced-child-termination child={component}");
    let _ = child.start_kill();
    let deadline = capped_deadline(global_deadline, FORCED_REAP_GRACE);
    let _ = timeout(remaining(deadline), child.wait()).await;
}

pub(crate) fn capped_deadline(global_deadline: Instant, cap: Duration) -> Instant {
    global_deadline.min(Instant::now() + cap)
}

pub(crate) fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

pub(crate) fn send_signal(pid: u32, signal: i32) {
    #[cfg(unix)]
    // SAFETY: `kill` does not dereference memory. The PID came from a live child.
    unsafe {
        libc::kill(pid as i32, signal);
    }
    #[cfg(not(unix))]
    let _ = (pid, signal);
}
