//! The public listener (Caddy) and the readiness contract it fronts.

use crate::{Result, invalid};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream},
    process::Stdio,
    time::Duration,
};
use tokio::process::{Child, Command};

/// The loopback port the synchronization server binds behind ingress.
pub(crate) const SERVER_PORT: u16 = 8787;
/// The public client listener; health checks probe readiness through it.
const PUBLIC_PORT: u16 = 8080;
const CADDYFILE: &str = "/etc/neoseq/Caddyfile";
const CADDY_CONFIG_DIR: &str = "/run/neoseq/caddy/config";
const CADDY_DATA_DIR: &str = "/run/neoseq/caddy/data";

pub(crate) fn prepare_runtime() -> Result<()> {
    fs::create_dir_all(CADDY_CONFIG_DIR)?;
    fs::create_dir_all(CADDY_DATA_DIR)?;
    Ok(())
}

pub(crate) fn spawn() -> Result<Child> {
    Ok(Command::new("caddy")
        .args(["run", "--config", CADDYFILE, "--adapter", "caddyfile"])
        .env("XDG_CONFIG_HOME", CADDY_CONFIG_DIR)
        .env("XDG_DATA_HOME", CADDY_DATA_DIR)
        .stdin(Stdio::null())
        .spawn()?)
}

pub(crate) async fn server_ready() -> bool {
    readiness_probe(SERVER_PORT).await
}

pub(crate) async fn public_ready() -> bool {
    readiness_probe(PUBLIC_PORT).await
}

/// The `health` operation: the public readiness contract, which already
/// proves the server and its database.
pub(crate) async fn health() -> Result<()> {
    if public_ready().await {
        Ok(())
    } else {
        Err(invalid("appliance is not ready").into())
    }
}

async fn readiness_probe(port: u16) -> bool {
    tokio::task::spawn_blocking(move || readiness_probe_blocking(port))
        .await
        .unwrap_or(false)
}

fn readiness_probe_blocking(port: u16) -> bool {
    let timeout = Duration::from_secs(2);
    let address = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, timeout) else {
        return false;
    };
    if stream.set_read_timeout(Some(timeout)).is_err()
        || stream.set_write_timeout(Some(timeout)).is_err()
        || write!(
            stream,
            "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .is_err()
    {
        return false;
    }

    let mut response = Vec::new();
    if stream.take(8 * 1024).read_to_end(&mut response).is_err() {
        return false;
    }
    readiness_response(&response)
}

fn readiness_response(response: &[u8]) -> bool {
    let Some(header_end) = response.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
        return false;
    };
    response.starts_with(b"HTTP/1.1 200 ") && response[header_end + 4..] == *b"ready\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_requires_success_and_the_expected_body() {
        let ready = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nready\n";
        assert!(readiness_response(ready));

        let unavailable = b"HTTP/1.1 503 Service Unavailable\r\n\r\nnot ready\n";
        assert!(!readiness_response(unavailable));
        assert!(!readiness_response(b"HTTP/1.1 200 OK\r\n\r\nok\n"));
    }
}
