use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde_json::json;

use super::command::START_CANCELLED;
use super::config::{RoutingInput, bootstrap_dns};
use super::core::Core;
use crate::config::profile::Profile;

pub(super) fn check(
    core: &Core,
    profile: &Profile,
    input: RoutingInput<'_>,
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    check_with_mark(core, profile, input, Some(666), cancelled)
}

pub(super) fn check_with_mark(
    core: &Core,
    profile: &Profile,
    input: RoutingInput<'_>,
    default_mark: Option<u32>,
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    if profile.address.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let (servers, tag) = bootstrap_dns(profile, input)?;
    let port = crate::net::allocate_loopback_port()?;
    let mut config = json!({
        "log":{"level":"warn"},
        "dns":{"servers":servers,"final":tag,"strategy":"ipv4_only"},
        "inbounds":[{"type":"direct","listen":"127.0.0.1","listen_port":port,"network":"tcp","override_port":53}],
        "route":{"rules":[{"action":"hijack-dns"}],"auto_detect_interface":true}
    });
    if let Some(mark) = default_mark {
        config["route"]["default_mark"] = json!(mark);
    }
    let runtime = crate::paths::ensure_runtime_dir()?;
    let path = tempfile::Builder::new()
        .prefix("bootstrap-")
        .suffix(".json")
        .tempfile_in(runtime)?
        .into_temp_path();
    crate::atomic_write::write(&path, &serde_json::to_vec(&config)?)?;
    let mut child = core.spawn_probe(&path)?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut stream = loop {
        ensure!(!cancelled(), START_CANCELLED);
        ensure!(
            child.0.try_wait()?.is_none(),
            "Bootstrap DNS service exited before lookup"
        );
        ensure!(Instant::now() < deadline, "Bootstrap DNS service timed out");
        if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(100)) {
            break stream;
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    lookup(&mut stream, &profile.address, deadline, cancelled)
        .context("Bootstrap DNS could not resolve the VPN server")
}

fn lookup(
    stream: &mut TcpStream,
    host: &str,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    let name = url::Host::parse(host)?.to_string();
    let mut query = vec![0, 0, 0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.trim_end_matches('.').split('.') {
        ensure!((1..=63).contains(&label.len()), "invalid hostname label");
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    ensure!(query.len() < 269, "VPN hostname too long");
    query.extend([0, 0, 1, 0, 1]);
    let size = (query.len() - 2) as u16;
    query[..2].copy_from_slice(&size.to_be_bytes());
    stream.set_write_timeout(Some(Duration::from_millis(200)))?;
    stream.write_all(&query)?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    let mut reply = Vec::new();
    let mut buf = [0; 1024];
    loop {
        ensure!(!cancelled(), START_CANCELLED);
        ensure!(Instant::now() < deadline, "DNS lookup timed out");
        match stream.read(&mut buf) {
            Ok(0) => anyhow::bail!("DNS connection closed"),
            Ok(n) => reply.extend_from_slice(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
        if reply.len() >= 2
            && reply.len() >= 2 + usize::from(u16::from_be_bytes([reply[0], reply[1]]))
        {
            break;
        }
    }
    ensure!(
        reply.len() >= 14 && reply[2..4] == query[2..4] && reply[4] & 0x80 != 0,
        "invalid DNS response"
    );
    ensure!(reply[5] & 15 == 0, "DNS response code {}", reply[5] & 15);
    ensure!(
        has_ipv4_answer(&reply[2..]) == Some(true),
        "no IPv4 address record"
    );
    Ok(())
}

fn skip_name(mut bytes: &[u8]) -> Option<&[u8]> {
    loop {
        let (&len, tail) = bytes.split_first()?;
        bytes = match len {
            0 => return Some(tail),
            1..=63 => tail.get(usize::from(len)..)?,
            192.. => return tail.get(1..),
            _ => return None,
        };
    }
}

fn has_ipv4_answer(message: &[u8]) -> Option<bool> {
    let count = u16::from_be_bytes(message.get(6..8)?.try_into().ok()?);
    let mut records = skip_name(message.get(12..)?)?.get(4..)?;
    for _ in 0..count {
        let fields = skip_name(records)?;
        let len = usize::from(u16::from_be_bytes(fields.get(8..10)?.try_into().ok()?));
        records = fields.get(10 + len..)?;
        if fields[..4] == [0, 1, 0, 1] && len == 4 {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cname_alone_is_not_an_address() {
        let mut reply = vec![0; 12];
        reply[7] = 1;
        reply.extend([1, b'a', 0, 0, 1, 0, 1]);
        reply.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 3, 1, b'b', 0]);
        assert_eq!(has_ipv4_answer(&reply), Some(false));
        reply[7] = 2;
        reply.extend([1, b'b', 0, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 127, 0, 0, 1]);
        assert_eq!(has_ipv4_answer(&reply), Some(true));
        reply.pop();
        assert_eq!(has_ipv4_answer(&reply), None);
    }
}
