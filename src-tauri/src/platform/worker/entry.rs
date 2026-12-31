use super::{RemoteRow, RemoteStat, native_id, remote_name};
use crate::domain::{Entry, EntryKind, RemoteEntry};
use std::{
    ffi::OsStr,
    fs::{DirEntry, FileType, Metadata},
    io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const JS_DATE_LIMIT_MS: i64 = 8_640_000_000_000_000;
// Outside the JS Date range; keeps unknown timestamps in one i64 without
// sacrificing epoch zero or pre-epoch values, or allocating an Option tag.
pub(super) const UNKNOWN_MODIFIED_AT_MS: i64 = i64::MIN;
const MAX_SIZE: u64 = 9_007_199_254_740_991;

// One native component per entry; the listing retains the root only once.
pub(super) struct StoredEntry {
    pub(super) name: Box<OsStr>,
    pub(super) kind: EntryKind,
    pub(super) modified_at_ms: i64,
    pub(super) size_bytes: u64,
    /// Fits into what is left of the 40 bytes.
    pub(super) remote: Option<RemoteEntry>,
}
impl StoredEntry {
    pub(super) fn from_dir_entry(item: &DirEntry) -> Self {
        // DirEntry metadata does not follow links and is cached on Windows.
        Self::from_parts(
            item.file_name().into_boxed_os_str(),
            item.file_type(),
            item.metadata().as_ref().ok(),
        )
    }

    /// The values a listing read gives, from the `symlink_metadata` of one
    /// name checked again after a change notification.
    /// Windows checks a name again with `FindFirstFileW` (`from_find_data`).
    #[cfg(any(test, not(windows)))]
    pub(super) fn from_metadata(name: &OsStr, metadata: &Metadata) -> Self {
        Self::from_parts(name.into(), Ok(metadata.file_type()), Some(metadata))
    }

    /// The values `from_dir_entry` gives on Windows, from the same directory
    /// record fields the enumeration reads (`WIN32_FIND_DATAW`): a reparse
    /// point whose tag is a name surrogate is a link, as `FileType` decides;
    /// `last_write` counts 100 ns intervals since 1601.
    #[cfg(windows)]
    pub(super) fn from_find_data(
        name: &OsStr,
        attributes: u32,
        reparse_tag: u32,
        size: u64,
        last_write: u64,
    ) -> Self {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        // `IsReparseTagNameSurrogate`.
        const NAME_SURROGATE: u32 = 0x2000_0000;
        const INTERVALS_PER_SECOND: u64 = 10_000_000;
        const INTERVALS_TO_UNIX_EPOCH: u64 = 11_644_473_600 * INTERVALS_PER_SECOND;
        let kind = if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            && reparse_tag & NAME_SURROGATE != 0
        {
            EntryKind::Link
        } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            EntryKind::Folder
        } else {
            EntryKind::File
        };
        let intervals = |count: u64| {
            // The remainder is below 10^7, so the nanoseconds fit in u32.
            Duration::new(
                count / INTERVALS_PER_SECOND,
                (count % INTERVALS_PER_SECOND) as u32 * 100,
            )
        };
        // The same truncation toward zero `modified_at_ms` applies.
        let modified = if last_write >= INTERVALS_TO_UNIX_EPOCH {
            duration_ms(intervals(last_write - INTERVALS_TO_UNIX_EPOCH))
        } else {
            duration_ms(intervals(INTERVALS_TO_UNIX_EPOCH - last_write)).map(|millis| -millis)
        };
        Self {
            name: name.into(),
            kind,
            modified_at_ms: modified.unwrap_or(UNKNOWN_MODIFIED_AT_MS),
            size_bytes: if kind == EntryKind::File && size <= MAX_SIZE {
                size
            } else {
                u64::MAX
            },
            remote: None,
        }
    }

    fn from_parts(
        name: Box<OsStr>,
        file_type: io::Result<FileType>,
        metadata: Option<&Metadata>,
    ) -> Self {
        let kind = match file_type {
            Ok(t) if t.is_symlink() => EntryKind::Link,
            Ok(t) if t.is_dir() => EntryKind::Folder,
            Ok(t) if t.is_file() => EntryKind::File,
            Ok(_) | Err(_) => EntryKind::Unknown,
        };
        let size_bytes = metadata
            .filter(|m| kind == EntryKind::File && m.is_file())
            .map(Metadata::len)
            .filter(|size| *size <= MAX_SIZE)
            .unwrap_or(u64::MAX);
        Self {
            name,
            kind,
            modified_at_ms: metadata
                .and_then(|m| modified_at_ms(m.modified()))
                .unwrap_or(UNKNOWN_MODIFIED_AT_MS),
            size_bytes,
            remote: None,
        }
    }

    pub(super) fn from_server(row: RemoteRow) -> Self {
        let (name, locked) = remote_name::show(&row.name);
        let mut entry = Self {
            name: OsStr::new(&name).into(),
            kind: row.stat.kind,
            modified_at_ms: UNKNOWN_MODIFIED_AT_MS,
            size_bytes: u64::MAX,
            remote: Some(RemoteEntry {
                mode: 0,
                link: row.stat.kind == EntryKind::Link,
                locked,
            }),
        };
        entry.describe(row.stat);
        entry
    }

    /// Says something else about the entry than before: for a link what it
    /// leads to.
    pub(super) fn describe(&mut self, stat: RemoteStat) {
        let size = stat.size.filter(|_| stat.kind == EntryKind::File);
        let modified = stat.modified.map(|seconds| i64::from(seconds) * 1000);
        self.kind = stat.kind;
        self.modified_at_ms = modified.unwrap_or(UNKNOWN_MODIFIED_AT_MS);
        self.size_bytes = size.filter(|size| *size <= MAX_SIZE).unwrap_or(u64::MAX);
        if let Some(told) = &mut self.remote {
            told.mode = (stat.mode.unwrap_or_default() & 0o7777) as u16;
        }
    }

    pub(super) fn id(&self) -> String {
        match self.remote {
            None => native_id::encode(&self.name),
            Some(told) => remote_name::encode(&self.name.to_string_lossy(), told.locked),
        }
    }

    pub(super) fn display(&self) -> Entry {
        Entry {
            id: self.id(),
            name: self.name.to_string_lossy().into_owned(),
            kind: self.kind,
            modified_at_ms: (self.modified_at_ms != UNKNOWN_MODIFIED_AT_MS)
                .then_some(self.modified_at_ms),
            size_bytes: (self.kind == EntryKind::File && self.size_bytes <= MAX_SIZE)
                .then_some(self.size_bytes),
            remote: self.remote,
        }
    }
}

fn modified_at_ms(modified: io::Result<SystemTime>) -> Option<i64> {
    let (duration, sign) = match modified.ok()?.duration_since(UNIX_EPOCH) {
        Ok(duration) => (duration, 1),
        Err(error) => (error.duration(), -1),
    };
    duration_ms(duration).map(|millis| millis * sign)
}

fn duration_ms(duration: Duration) -> Option<i64> {
    if duration > Duration::from_millis(JS_DATE_LIMIT_MS.unsigned_abs()) {
        return None;
    }
    // Sub-millisecond precision is truncated toward zero on both sides of epoch.
    i64::try_from(duration.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_preserves_epoch_and_signed_milliseconds() {
        for millis in [0_i64, 1, -1, 1_700_000_000_123, -1_234_567] {
            let duration = Duration::from_millis(millis.unsigned_abs());
            let time = if millis < 0 {
                UNIX_EPOCH - duration
            } else {
                UNIX_EPOCH + duration
            };
            assert_eq!(modified_at_ms(Ok(time)), Some(millis));
        }
    }

    #[test]
    fn conversion_truncates_submillisecond_precision_toward_zero() {
        for (nanos, expected) in [(999_999, 0), (1_999_999, 1)] {
            let duration = Duration::from_nanos(nanos);
            assert_eq!(modified_at_ms(Ok(UNIX_EPOCH + duration)), Some(expected));
            assert_eq!(modified_at_ms(Ok(UNIX_EPOCH - duration)), Some(-expected));
        }
    }

    #[test]
    fn conversion_rejects_unavailable_and_outside_date_range() {
        assert_eq!(
            modified_at_ms(Err(io::ErrorKind::PermissionDenied.into())),
            None
        );
        let limit = Duration::from_millis(JS_DATE_LIMIT_MS.unsigned_abs());
        for (duration, expected) in [
            (limit, Some(JS_DATE_LIMIT_MS)),
            (limit - Duration::from_millis(1), Some(JS_DATE_LIMIT_MS - 1)),
            (limit + Duration::from_nanos(1), None),
            (limit + Duration::from_millis(1), None),
            (Duration::MAX, None),
        ] {
            assert_eq!(duration_ms(duration), expected);
        }
    }

    #[test]
    fn stored_unknown_serializes_explicit_null() {
        let stored = StoredEntry {
            size_bytes: u64::MAX,
            name: OsStr::new("unknown").into(),
            kind: EntryKind::File,
            modified_at_ms: UNKNOWN_MODIFIED_AT_MS,
            remote: None,
        };
        let wire = serde_json::to_value(stored.display()).unwrap();
        assert_eq!(wire.get("modifiedAtMs"), Some(&serde_json::Value::Null));
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn stored_entry_uses_40_bytes_including_size() {
        assert_eq!(std::mem::size_of::<StoredEntry>(), 40);
    }
}
