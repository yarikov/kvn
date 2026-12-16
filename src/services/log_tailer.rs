use jiff::{Timestamp, ZonedDateTime};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::path::PathBuf;

pub fn prune_log_to_lines(path: &Path, max_lines: u32) -> anyhow::Result<()> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let file_len = file.metadata()?.len();
    if max_lines == 0 {
        return if file_len == 0 {
            Ok(())
        } else {
            crate::atomic_write::write(path, &[])
        };
    }
    let start = tail_start(&mut file, file_len, max_lines as usize)?;
    if start == 0 {
        return Ok(());
    }

    file.seek(SeekFrom::Start(start))?;
    let mut retained = Vec::with_capacity((file_len - start) as usize);
    file.read_to_end(&mut retained)?;
    crate::atomic_write::write(path, &retained)
}

fn tail_start(file: &mut File, file_len: u64, max_lines: usize) -> std::io::Result<u64> {
    const CHUNK_SIZE: u64 = 8 * 1024;

    let mut cursor = file_len;
    let mut newline_count = 0;
    while cursor > 0 {
        let chunk_start = cursor.saturating_sub(CHUNK_SIZE);
        let mut chunk = vec![0; (cursor - chunk_start) as usize];
        file.seek(SeekFrom::Start(chunk_start))?;
        file.read_exact(&mut chunk)?;

        for (index, byte) in chunk.iter().enumerate().rev() {
            let position = chunk_start + index as u64;
            if *byte == b'\n' && position != file_len.saturating_sub(1) {
                newline_count += 1;
                if newline_count == max_lines {
                    return Ok(position + 1);
                }
            }
        }
        cursor = chunk_start;
    }
    Ok(0)
}

pub fn append_app_log(level: &str, message: &str) {
    let now = ZonedDateTime::now();
    let path = crate::paths::app_log_path();
    if let Ok(mut file) = OpenOptions::new().append(true).create(true).open(&path) {
        let message = message.replace(['\n', '\r'], " ");
        let _ = writeln!(
            file,
            "{} {} {}",
            now.strftime("%z %Y-%m-%d %H:%M:%S"),
            level,
            message
        );
    }
}

pub struct LogTailer {
    files: Vec<(PathBuf, &'static str, u64)>,
}

impl LogTailer {
    pub fn new(files: Vec<(PathBuf, &'static str)>) -> Self {
        let files = files
            .into_iter()
            .map(|(p, tag)| {
                let pos = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                (p, tag, pos)
            })
            .collect();
        Self { files }
    }

    #[cfg(test)]
    pub fn test_new(files: Vec<(PathBuf, &'static str)>) -> Self {
        let files = files.into_iter().map(|(p, tag)| (p, tag, 0)).collect();
        Self { files }
    }

    pub fn tail(&mut self) -> Vec<String> {
        let mut entries: Vec<(Timestamp, String)> = Vec::new();

        for (path, tag, pos) in self.files.iter_mut() {
            let Ok(mut file) = File::open(path) else {
                continue;
            };
            let Ok(metadata) = file.metadata() else {
                continue;
            };
            let file_len = metadata.len();

            if *pos > file_len {
                *pos = 0;
            }

            if file.seek(SeekFrom::Start(*pos)).is_ok() {
                let mut reader = BufReader::new(file);
                let mut timestamp = None;
                for line in reader.by_ref().lines().map_while(Result::ok) {
                    if line.trim().is_empty() {
                        continue;
                    }
                    entries.push(format_entry(&line, tag, &mut timestamp));
                }
                if let Ok(new_pos) = reader.stream_position() {
                    *pos = new_pos;
                }
            }
        }

        entries.sort_by_key(|a| a.0);
        entries.into_iter().map(|(_, line)| line).collect()
    }

    pub fn load_history(&mut self, start_positions: &[u64], max_lines: usize) -> Vec<String> {
        if max_lines == 0 {
            return Vec::new();
        }

        let mut entries = Vec::new();
        for (index, (path, tag, pos)) in self.files.iter_mut().enumerate() {
            let Ok(mut file) = File::open(path) else {
                continue;
            };
            let Ok(metadata) = file.metadata() else {
                continue;
            };
            let file_len = metadata.len();
            let requested_start = start_positions.get(index).copied().unwrap_or(file_len);
            let start = if requested_start <= file_len {
                requested_start
            } else {
                0
            };

            let mut timestamp = None;
            for line in read_last_lines(&mut file, start, file_len, max_lines) {
                if line.trim().is_empty() {
                    continue;
                }
                entries.push(format_entry(&line, tag, &mut timestamp));
            }
            *pos = file_len;
        }

        entries.sort_by_key(|entry| entry.0);
        let keep_from = entries.len().saturating_sub(max_lines);
        entries
            .into_iter()
            .skip(keep_from)
            .map(|(_, line)| line)
            .collect()
    }
}

fn format_entry(
    line: &str,
    tag: &str,
    previous_timestamp: &mut Option<ZonedDateTime>,
) -> (Timestamp, String) {
    if let Some((time, prefix_len)) = parse_timestamp(line) {
        let remainder = line.get(prefix_len..).unwrap_or_default();
        let entry = format!("{tag} {}{remainder}", time.strftime("%H:%M:%S"));
        let timestamp = time.timestamp();
        *previous_timestamp = Some(time);
        return (timestamp, entry);
    }
    if let Some(time) = previous_timestamp {
        return (
            time.timestamp(),
            format!("{tag} {} {line}", time.strftime("%H:%M:%S")),
        );
    }
    (Timestamp::MIN, format!("{tag} {line}"))
}

fn read_last_lines(file: &mut File, start: u64, end: u64, limit: usize) -> Vec<String> {
    const CHUNK_SIZE: u64 = 8 * 1024;

    let mut cursor = end;
    let mut newline_count = 0;
    let mut chunks = Vec::new();
    while cursor > start && newline_count <= limit {
        let chunk_start = cursor.saturating_sub(CHUNK_SIZE).max(start);
        let mut chunk = vec![0; (cursor - chunk_start) as usize];
        if file.seek(SeekFrom::Start(chunk_start)).is_err() || file.read_exact(&mut chunk).is_err()
        {
            return Vec::new();
        }
        newline_count += chunk.iter().filter(|byte| **byte == b'\n').count();
        chunks.push(chunk);
        cursor = chunk_start;
    }

    chunks.reverse();
    let bytes = chunks.concat();
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(limit)..]
        .iter()
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect()
}

fn parse_timestamp(line: &str) -> Option<(ZonedDateTime, usize)> {
    if let Some(prefix) = line.get(..29)
        && prefix.as_bytes()[25] == b'.'
        && let Ok(dt) = ZonedDateTime::strptime("%z %Y-%m-%d %H:%M:%S%.3f", prefix)
    {
        return Some((dt, 29));
    }
    if let Some(prefix) = line.get(..25)
        && let Ok(dt) = ZonedDateTime::strptime("%z %Y-%m-%d %H:%M:%S", prefix)
    {
        return Some((dt, 25));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn app_log_writes_multiline_diagnostics_as_one_record() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = crate::test_helpers::EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let _state_home = crate::test_helpers::EnvVarGuard::set("XDG_STATE_HOME", dir.path());
        crate::paths::ensure_config_dirs().unwrap();
        let path = crate::paths::app_log_path();

        append_app_log(
            "ERROR",
            "Connection blocked: settings.json is invalid\nexpected comma",
        );

        let raw = std::fs::read_to_string(path).unwrap();
        let record = raw.lines().next().unwrap();
        assert_eq!(raw.lines().count(), 1);
        assert!(parse_timestamp(record).is_some());
        assert!(
            record.ends_with("ERROR Connection blocked: settings.json is invalid expected comma")
        );
    }

    #[test]
    fn prune_keeps_last_physical_lines_verbatim() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(temp.path(), b"one\ntwo\nplain continuation\nfour\n").unwrap();

        prune_log_to_lines(temp.path(), 2).unwrap();

        assert_eq!(
            std::fs::read_to_string(temp.path()).unwrap(),
            "plain continuation\nfour\n"
        );
    }

    #[test]
    fn prune_handles_file_without_trailing_newline() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(temp.path(), b"one\ntwo\nthree").unwrap();

        prune_log_to_lines(temp.path(), 2).unwrap();

        assert_eq!(std::fs::read_to_string(temp.path()).unwrap(), "two\nthree");
    }

    #[test]
    fn prune_leaves_file_at_or_below_limit_unchanged() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let contents = b"one\ntwo\n";
        std::fs::write(temp.path(), contents).unwrap();

        prune_log_to_lines(temp.path(), 2).unwrap();

        assert_eq!(std::fs::read(temp.path()).unwrap(), contents);
    }

    #[test]
    fn prune_finds_boundary_across_read_chunks() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let long = "x".repeat(9_000);
        std::fs::write(temp.path(), format!("old\n{long}\nlast\n")).unwrap();

        prune_log_to_lines(temp.path(), 2).unwrap();

        assert_eq!(
            std::fs::read_to_string(temp.path()).unwrap(),
            format!("{long}\nlast\n")
        );
    }

    #[test]
    fn prune_handles_missing_and_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.log");
        prune_log_to_lines(&missing, 10).unwrap();

        let empty = dir.path().join("empty.log");
        std::fs::write(&empty, []).unwrap();
        prune_log_to_lines(&empty, 10).unwrap();
        assert!(std::fs::read(empty).unwrap().is_empty());
    }

    #[test]
    fn prune_zero_limit_empties_file() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(temp.path(), b"one\ntwo\n").unwrap();

        prune_log_to_lines(temp.path(), 0).unwrap();

        assert!(std::fs::read(temp.path()).unwrap().is_empty());
    }

    #[test]
    fn prune_replaces_file_atomically_without_leaving_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        std::fs::write(&path, b"old\nrecent\n").unwrap();

        prune_log_to_lines(&path, 1).unwrap();

        assert!(!dir.path().join("app.log.tmp").exists());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "recent\n");
    }

    #[test]
    fn tail_reads_new_lines() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        writeln!(temp, "+0000 2024-01-01 00:00:00 INFO log line 1").unwrap();
        writeln!(temp, "+0000 2024-01-01 00:00:01 INFO log line 2").unwrap();
        let path = temp.path().to_path_buf();

        let mut tailer = LogTailer::test_new(vec![(path, "[app]")]);
        let lines = tailer.tail();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("[app] 00:00:00 INFO log line 1"));
        assert!(lines[1].starts_with("[app] 00:00:01 INFO log line 2"));
    }

    #[test]
    fn tail_preserves_lines_as_is() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        writeln!(temp, "+0000 2024-01-01 00:00:00 INFO hello").unwrap();
        writeln!(temp, "+0000 2024-01-01 00:00:01 WARN plain line").unwrap();
        let path = temp.path().to_path_buf();

        let mut tailer = LogTailer::test_new(vec![(path, "[app]")]);
        let lines = tailer.tail();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("[app] 00:00:00 INFO hello"));
        assert!(lines[1].starts_with("[app] 00:00:01 WARN plain line"));
    }

    #[test]
    fn tail_resets_on_rotation() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            temp,
            "+0000 2024-01-01 00:00:00 INFO this is a long old log line"
        )
        .unwrap();
        let path = temp.path().to_path_buf();

        let mut tailer = LogTailer::test_new(vec![(path.clone(), "[app]")]);
        let lines = tailer.tail();
        assert_eq!(lines.len(), 1);

        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(file, "+0000 2024-01-01 00:00:00 INFO new").unwrap();
        drop(file);

        let lines = tailer.tail();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("[app] 00:00:00 INFO new"));
    }

    #[test]
    fn tail_merges_two_files_chronologically() {
        let mut temp1 = tempfile::NamedTempFile::new().unwrap();
        let mut temp2 = tempfile::NamedTempFile::new().unwrap();

        writeln!(temp1, "+0300 2024-01-01 03:00:02 INFO from file 1").unwrap();
        writeln!(temp1, "+0300 2024-01-01 03:00:04 INFO from file 1 again").unwrap();

        writeln!(temp2, "+0000 2024-01-01 00:00:01 INFO from file 2").unwrap();
        writeln!(
            temp2,
            "+0000 2024-01-01 00:00:02.001 INFO from file 2 again"
        )
        .unwrap();

        let path1 = temp1.path().to_path_buf();
        let path2 = temp2.path().to_path_buf();

        let mut tailer = LogTailer::test_new(vec![(path1, "[app]"), (path2, "[sb]")]);
        let lines = tailer.tail();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("[sb] 00:00:01"));
        assert!(lines[1].starts_with("[app] 03:00:02"));
        assert!(lines[2].starts_with("[sb] 00:00:02"));
        assert!(lines[3].starts_with("[app] 03:00:04"));
    }

    #[test]
    fn history_starts_at_daemon_offsets_and_keeps_global_tail() {
        let mut app = tempfile::NamedTempFile::new().unwrap();
        let mut singbox = tempfile::NamedTempFile::new().unwrap();
        writeln!(app, "+0000 2024-01-01 00:00:00 INFO old app").unwrap();
        writeln!(singbox, "+0000 2024-01-01 00:00:00 INFO old sing-box").unwrap();
        app.flush().unwrap();
        singbox.flush().unwrap();
        let offsets = [
            app.as_file().metadata().unwrap().len(),
            singbox.as_file().metadata().unwrap().len(),
        ];

        writeln!(app, "+0000 2024-01-01 00:00:01 INFO app one").unwrap();
        writeln!(singbox, "+0000 2024-01-01 00:00:02 INFO sb two").unwrap();
        writeln!(app, "+0000 2024-01-01 00:00:03 INFO app three").unwrap();
        writeln!(singbox, "+0000 2024-01-01 00:00:04 INFO sb four").unwrap();
        app.flush().unwrap();
        singbox.flush().unwrap();

        let mut tailer = LogTailer::new(vec![
            (app.path().to_path_buf(), "[app]"),
            (singbox.path().to_path_buf(), "[sb]"),
        ]);
        assert_eq!(
            tailer.load_history(&offsets, 3),
            vec![
                "[sb] 00:00:02 INFO sb two",
                "[app] 00:00:03 INFO app three",
                "[sb] 00:00:04 INFO sb four",
            ]
        );

        writeln!(app, "+0000 2024-01-01 00:00:05 INFO appended").unwrap();
        app.flush().unwrap();
        assert_eq!(tailer.tail(), vec!["[app] 00:00:05 INFO appended"]);
    }

    #[test]
    fn history_reads_rotated_file_from_its_new_start() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        writeln!(temp, "+0000 2024-01-01 00:00:01 INFO new session").unwrap();
        temp.flush().unwrap();

        let mut tailer = LogTailer::new(vec![(temp.path().to_path_buf(), "[app]")]);
        assert_eq!(
            tailer.load_history(&[u64::MAX], 1000),
            vec!["[app] 00:00:01 INFO new session"]
        );
    }

    #[test]
    fn history_keeps_old_config_error_details_before_the_repair() {
        let mut app = tempfile::NamedTempFile::new().unwrap();
        writeln!(app, "+0000 2024-01-01 00:00:01 ERROR Connection blocked").unwrap();
        writeln!(app, "expected `,` or `}}` at line 12 column 22").unwrap();
        writeln!(app, "+0000 2024-01-01 00:00:02 INFO Configuration repaired").unwrap();
        app.flush().unwrap();
        let mut tailer = LogTailer::new(vec![(app.path().to_path_buf(), "[app]")]);
        let entries = [
            "[app] 00:00:01 ERROR Connection blocked",
            "[app] 00:00:01 expected `,` or `}` at line 12 column 22",
            "[app] 00:00:02 INFO Configuration repaired",
        ];

        assert_eq!(tailer.load_history(&[0], 3), entries);
        assert_eq!(tailer.load_history(&[0], 3), entries);
    }

    #[test]
    fn tail_tags_untimestamped_lines() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        writeln!(temp, "plain line without timestamp").unwrap();
        let path = temp.path().to_path_buf();

        let mut tailer = LogTailer::test_new(vec![(path, "[app]")]);
        let lines = tailer.tail();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("[app] plain line"));
    }

    #[test]
    fn parse_timestamp_valid() {
        let line = "+0300 2026-06-09 21:28:34 INFO hello";
        let (dt, prefix_len) = parse_timestamp(line).unwrap();
        assert_eq!(dt.year(), 2026);
        assert_eq!(dt.month(), 6);
        assert_eq!(dt.day(), 9);
        assert_eq!(prefix_len, 25);
    }

    #[test]
    fn parse_timestamp_from_real_singbox_line() {
        let line = "+0300 2026-06-10 09:35:55 DEBUG [4216981911 0ms] router: match[1] inbound=tun-in port=53 => hijack-dns";
        let (dt, prefix_len) = parse_timestamp(line).unwrap();
        assert_eq!(dt.hour(), 9);
        assert_eq!(dt.minute(), 35);
        assert_eq!(dt.second(), 55);
        assert_eq!(prefix_len, 25);
    }

    #[test]
    fn parse_timestamp_returns_none_for_malformed() {
        let line = "some random text without timestamp";
        assert!(parse_timestamp(line).is_none());
    }

    #[test]
    fn tail_handles_unicode_crossing_timestamp_byte_boundary() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        writeln!(temp, "aaaaaaaaaaaaaaaaaaaaaaaaé message").unwrap();
        let path = temp.path().to_path_buf();

        let mut tailer = LogTailer::test_new(vec![(path, "[sb]")]);
        assert_eq!(
            tailer.tail(),
            vec!["[sb] aaaaaaaaaaaaaaaaaaaaaaaaé message"]
        );
    }

    #[test]
    fn tail_strips_millisecond_timestamp_without_leaving_fraction() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        writeln!(temp, "+0300 2026-06-09 21:28:34.123 INFO hello").unwrap();
        let path = temp.path().to_path_buf();

        let mut tailer = LogTailer::test_new(vec![(path, "[sb]")]);
        assert_eq!(tailer.tail(), vec!["[sb] 21:28:34 INFO hello"]);
    }
}
