use std::io::{self, Read};
use std::process::{Child, Command, Output, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

pub(super) const START_CANCELLED: &str = "sing-box start was cancelled";

#[derive(Debug)]
pub(super) struct BinaryBeingWritten;

impl std::fmt::Display for BinaryBeingWritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the sing-box binary is being written")
    }
}

pub(super) fn spawn_singbox(command: &mut Command) -> Result<Child> {
    command.spawn().map_err(|error| {
        if error.raw_os_error() == Some(libc::ETXTBSY) {
            anyhow::Error::from(error).context(BinaryBeingWritten)
        } else {
            error.into()
        }
    })
}

pub(super) fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[must_use]
pub(crate) struct TemporaryChild(pub(super) Child);

impl Drop for TemporaryChild {
    fn drop(&mut self) {
        stop_child(&mut self.0);
    }
}

fn drain(mut pipe: impl Read + Send + 'static) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

fn finish(reader: Option<JoinHandle<io::Result<Vec<u8>>>>) -> Result<Vec<u8>> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    let bytes = reader
        .join()
        .ok()
        .context("sing-box output reader panicked")?;
    bytes.context("Failed to read sing-box output")
}

pub(super) fn run_until_exit(
    command: &mut Command,
    cancelled: &dyn Fn() -> bool,
    timeout: Option<Duration>,
) -> Result<Output> {
    let mut process = TemporaryChild(spawn_singbox(
        command.stdin(Stdio::null()).stderr(Stdio::piped()),
    )?);
    let child = &mut process.0;
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancelled() {
            anyhow::bail!(START_CANCELLED);
        }
        if let Some(limit) = timeout
            && started.elapsed() >= limit
        {
            anyhow::bail!("sing-box timed out after {limit:?}");
        }
        thread::sleep(Duration::from_millis(10));
    };
    Ok(Output {
        status,
        stdout: finish(stdout)?,
        stderr: finish(stderr)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_temporary_child_stops_and_reaps_it() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let process = TemporaryChild(Command::new("sleep").arg("10").spawn().unwrap());
        let path = format!("/proc/{}", process.0.id());
        drop(process);
        assert!(!std::path::Path::new(&path).exists());
    }

    #[test]
    fn run_until_exit_stops_a_cancelled_process() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let started = Instant::now();
        let error = run_until_exit(Command::new("sleep").arg("5"), &|| true, None).unwrap_err();
        assert_eq!(error.to_string(), START_CANCELLED);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn run_until_exit_stops_a_stalled_process() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let error = run_until_exit(
            Command::new("sleep").arg("5"),
            &|| false,
            Some(Duration::ZERO),
        )
        .unwrap_err();
        assert!(error.to_string().contains("timed out"));
    }

    #[test]
    fn run_until_exit_returns_the_status_and_stderr() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let output = run_until_exit(
            Command::new("sh").args(["-c", "echo rejected >&2; exit 3"]),
            &|| false,
            None,
        )
        .unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stderr, b"rejected\n");
    }
}
