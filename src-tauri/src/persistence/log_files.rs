use super::{
    logger::{LogError, LogEvent},
    paths::check_ancestors,
};
use serde::Serialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const MAX_LOG_BYTES: u64 = 512 * 1024;
pub(super) const LOG_NAMES: [&str; 3] = ["current.jsonl", "1.jsonl", "2.jsonl"];

pub(super) struct LogFiles {
    directory: PathBuf,
    _lock: File,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    timestamp_ms: u64,
    /// The same moment in UTC, for a person reading the file.
    time: String,
    #[serde(flatten)]
    event: &'a LogEvent,
}

impl LogFiles {
    pub(super) fn directory_for(root: &std::path::Path) -> PathBuf {
        root.join("logs")
    }

    pub(super) fn open(root: PathBuf) -> Result<Self, LogError> {
        let directory = Self::directory_for(&root);
        check_ancestors(&directory).map_err(|_| LogError::Io)?;
        fs::create_dir_all(&directory)?;
        let lock_path = root.join("logger.lock");
        check_ancestors(&lock_path).map_err(|_| LogError::Io)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path)?;
        lock.try_lock().map_err(|_| LogError::Busy)?;
        let files = Self {
            directory,
            _lock: lock,
        };
        for name in LOG_NAMES {
            files.recover(name)?;
        }
        Ok(files)
    }

    fn recover(&self, name: &str) -> Result<(), LogError> {
        let path = self.directory.join(name);
        check_ancestors(&path).map_err(|_| LogError::Io)?;
        let file = match OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        (&file).take(MAX_LOG_BYTES).read_to_end(&mut bytes)?;
        let end = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        let length = u64::try_from(end).map_err(|_| LogError::Io)?;
        if file.metadata()?.len() != length {
            file.set_len(length)?;
            file.sync_all()?;
        }
        Ok(())
    }

    pub(super) fn write(&self, event: &LogEvent) -> Result<(), LogError> {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| u64::try_from(duration.as_millis()).ok())
            .unwrap_or(0);
        let mut bytes = serde_json::to_vec(&Record {
            timestamp_ms,
            time: utc_text(timestamp_ms),
            event,
        })
        .map_err(|_| LogError::Io)?;
        bytes.push(b'\n');
        let length = u64::try_from(bytes.len()).map_err(|_| LogError::Io)?;
        if length > MAX_LOG_BYTES {
            return Err(LogError::Io);
        }
        let current = self.directory.join(LOG_NAMES[0]);
        check_ancestors(&current).map_err(|_| LogError::Io)?;
        let size = match fs::metadata(&current) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
        };
        if size.saturating_add(length) > MAX_LOG_BYTES {
            self.rotate()?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(current)?;
        file.write_all(&bytes)?;
        file.flush()?;
        Ok(())
    }

    fn rotate(&self) -> Result<(), LogError> {
        for name in LOG_NAMES {
            check_ancestors(&self.directory.join(name)).map_err(|_| LogError::Io)?;
        }
        match fs::remove_file(self.directory.join(LOG_NAMES[2])) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        for index in (0..2).rev() {
            match fs::rename(
                self.directory.join(LOG_NAMES[index]),
                self.directory.join(LOG_NAMES[index + 1]),
            ) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    pub(super) fn sync(&self) -> Result<(), LogError> {
        for name in LOG_NAMES {
            match OpenOptions::new()
                .write(true)
                .open(self.directory.join(name))
            {
                Ok(file) => file.sync_all()?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ` for milliseconds since 1970 (UTC, proleptic Gregorian).
fn utc_text(timestamp_ms: u64) -> String {
    let seconds = timestamp_ms / 1000;
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        timestamp_ms % 1000
    )
}

#[cfg(test)]
mod time_tests {
    use super::utc_text;

    #[test]
    fn utc_text_matches_known_moments() {
        assert_eq!(utc_text(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc_text(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(utc_text(1_797_048_195_123), "2026-12-12T04:03:15.123Z");
    }
}
