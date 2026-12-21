use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use tempfile::TempPath;
use uuid::Uuid;

use crate::app::model::Model;
use crate::app::msg::Msg;
use crate::config::profile::Profile;
use crate::singbox::config::RoutingInput;
use crate::singbox::core::Core;

pub(super) fn start(tx: &Sender<Msg>, model: &Model, id: Uuid) {
    let profile = model.config.profiles.iter().find(|p| p.id == id).cloned();
    let probe = model.config.settings.connectivity_probe.clone();
    let settings = model.config.settings.clone();
    let routing = model.routing.clone();
    let tx = tx.clone();
    thread::spawn(move || {
        let result = match (profile, probe.enabled, probe.url.as_deref()) {
            (Some(profile), true, Some(url)) => test_profile(
                &profile,
                url,
                RoutingInput {
                    settings: &settings,
                    routing: &routing,
                },
            )
            .map_err(Into::into),
            _ => Ok(None),
        };
        let _ = tx.send(Msg::TestResult { id, result });
    });
}

fn test_profile(
    profile: &Profile,
    url: &str,
    input: RoutingInput<'_>,
) -> anyhow::Result<Option<u64>> {
    let core = Core::load().context("Profile test failed")?;
    Ok(run_test(&core, profile, url, input)
        .inspect_err(|error| tracing::warn!("profile test failed: {error:#}"))
        .ok())
}

fn run_test(
    core: &Core,
    profile: &Profile,
    probe_url: &str,
    input: RoutingInput<'_>,
) -> anyhow::Result<u64> {
    let probe = crate::config::profile::parse_connectivity_probe_url(probe_url)?;
    let socks_port = crate::net::allocate_loopback_port()?;
    let config = write_test_config(profile, socks_port, input)?;
    let _process = core.spawn_probe(&config)?;

    let addr = format!("127.0.0.1:{socks_port}");
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(stream) = TcpStream::connect(&addr) {
            return socks5_connect_latency(stream, &probe);
        }
        thread::sleep(Duration::from_millis(80));
    }
    anyhow::bail!("sing-box did not open SOCKS5 port within 3 s")
}

fn write_test_config(
    profile: &Profile,
    socks_port: u16,
    input: RoutingInput<'_>,
) -> anyhow::Result<TempPath> {
    let config = crate::singbox::config::generate_test_config(profile, socks_port, input)?;
    crate::paths::ensure_runtime_dir()?;
    let path = crate::paths::temp_test_config_path(&profile.id)?;
    crate::atomic_write::write(&path, &serde_json::to_vec(&config)?)?;
    Ok(TempPath::try_from_path(path)?)
}

fn socks5_connect_latency(mut stream: TcpStream, probe: &url::Url) -> anyhow::Result<u64> {
    let host = probe
        .host_str()
        .context("connectivity probe URL is missing a host")?;
    let host_bytes = host.as_bytes();
    anyhow::ensure!(
        host_bytes.len() <= u8::MAX as usize,
        "connectivity probe host is too long"
    );
    let port = probe
        .port_or_known_default()
        .context("connectivity probe URL has no port")?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    stream.write_all(&[0x05, 0x01, 0x00])?;
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp)?;
    anyhow::ensure!(resp == [0x05, 0x00], "SOCKS5 auth negotiation failed");

    let mut req = vec![0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8];
    req.extend_from_slice(host_bytes);
    req.push((port >> 8) as u8);
    req.push((port & 0xff) as u8);
    stream.write_all(&req)?;

    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    anyhow::ensure!(hdr[0] == 0x05 && hdr[1] == 0x00, "SOCKS5 CONNECT rejected");
    match hdr[3] {
        0x01 => {
            let mut b = [0u8; 6];
            stream.read_exact(&mut b)?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len)?;
            let mut b = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut b)?;
        }
        0x04 => {
            let mut b = [0u8; 18];
            stream.read_exact(&mut b)?;
        }
        _ => anyhow::bail!("unknown SOCKS5 address type"),
    }

    let request_target = match probe.query() {
        Some(query) => format!("{}?{query}", probe.path()),
        None => probe.path().to_string(),
    };
    let host_header = match probe.host().expect("validated probe host") {
        url::Host::Ipv6(address) => format!("[{address}]"),
        host => host.to_string(),
    };
    let host_header = probe
        .port()
        .map_or(host_header.clone(), |port| format!("{host_header}:{port}"));
    let request = format!(
        "GET {request_target} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n"
    );

    let start = Instant::now();
    let mut buf = [0u8; 16];
    if probe.scheme() == "https" {
        let mut tls = rustls::StreamOwned::new(probe_tls_connection(host)?, stream);
        tls.write_all(request.as_bytes())?;
        tls.read_exact(&mut buf)?;
    } else {
        stream.write_all(request.as_bytes())?;
        stream.read_exact(&mut buf)?;
    }
    Ok(start.elapsed().as_millis() as u64)
}

fn probe_tls_connection(host: &str) -> anyhow::Result<rustls::ClientConnection> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .context("failed to configure connectivity probe TLS versions")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .context("invalid connectivity probe TLS server name")?;
    rustls::ClientConnection::new(std::sync::Arc::new(config), server_name)
        .context("failed to initialize connectivity probe TLS")
}

#[cfg(test)]
mod tests {
    use super::{RoutingInput, probe_tls_connection, write_test_config};
    use crate::config::profile::Profile;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn https_probe_initializes_with_aws_lc_rs() {
        probe_tls_connection("example.com").unwrap();
    }

    #[test]
    fn latency_test_config_is_private_and_removed_on_drop() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        let _runtime = crate::test_helpers::EnvVarGuard::set("XDG_RUNTIME_DIR", runtime.path());
        let profile =
            Profile::new_vless("Test".into(), "1.2.3.4".into(), 443, "secret-uuid".into());
        let path = write_test_config(
            &profile,
            1080,
            RoutingInput {
                settings: &Default::default(),
                routing: &Default::default(),
            },
        )
        .unwrap();

        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let config_path = path.to_path_buf();
        drop(path);
        assert!(!config_path.exists());
    }
}
