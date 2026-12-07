//! Test-only phase timers for the copy measurements (P0). Outside `cfg(test)`
//! `timed!` is the bare expression, so a product build carries no timer,
//! counter or branch. In a test build a disabled recorder costs one atomic load.

/// Evaluates `$body`. In a test build with the recorder enabled, adds its
/// elapsed time and one call to `$phase`.
#[cfg(test)]
macro_rules! timed {
    ($phase:ident, $body:expr) => {
        $crate::platform::file_operations::phase_probe::time(
            $crate::platform::file_operations::phase_probe::Phase::$phase,
            || $body,
        )
    };
}
#[cfg(not(test))]
macro_rules! timed {
    ($phase:ident, $body:expr) => {
        $body
    };
}
pub(crate) use timed;

#[cfg(test)]
pub(crate) use recorder::*;

#[cfg(test)]
mod recorder {
    use std::{
        sync::{
            Mutex, MutexGuard,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::Instant,
    };

    /// Where a copy job spends its time. Phases are timed on the job thread
    /// and on every copy worker, and each phase's total is summed across those
    /// threads, so with more than one worker the phases can add up to more
    /// than the wall time. On any one thread no timed phase contains another.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Phase {
        /// (a) The barrier after each intent record.
        IntentSync,
        /// (b) A barrier a result record triggered (64 records, 64 KiB, 250 ms).
        ResultSync,
        /// (b) The final barrier after the `Finished` record.
        FinishSync,
        /// Serializing and writing one journal record (no barrier).
        JournalAppend,
        /// Publishing a snapshot to the in-memory job table.
        Publish,
        /// (c) The byte loop for the unnamed stream, or the whole `CopyFile2` call,
        /// which also copies the named streams it copies.
        DataCopy,
        /// (d) `Listing::next`: the handle-based directory query or its `read_dir`
        /// fallback.
        Enumerate,
        /// (d) Opening a child by path (`capture_source`), which only the `read_dir`
        /// fallback does.
        CaptureChild,
        /// (d) Opening the source: `guarded_io::open_named` relative to its parent
        /// (or `guarded_io::open` for a path-captured child), with its identity.
        OpenSource,
        /// (d) The occupied-target check (`symlink_metadata`), and the probe after a
        /// `CopyFile2` failure.
        TargetProbe,
        /// (d) `inspect_basic` of the opened source.
        InspectBasic,
        /// (d) ADS inventory and stream handles before the copy.
        StreamCapture,
        /// (d) Creating the target relative to its parent, and its identity; also
        /// post-check 1's `info` of the `CopyFile2` target, read through a duplicate
        /// of `CopyFile2`'s own target handle, and of the parent.
        CreateTarget,
        /// (d) Copying named streams.
        NamedStreamCopy,
        /// (d) Rechecking the source and target stream inventories after the copy.
        StreamVerify,
        /// (d) `apply_basic` on a file or a finished folder.
        ApplyBasic,
    }

    pub(crate) const PHASES: [Phase; 16] = [
        Phase::IntentSync,
        Phase::ResultSync,
        Phase::FinishSync,
        Phase::JournalAppend,
        Phase::Publish,
        Phase::DataCopy,
        Phase::Enumerate,
        Phase::CaptureChild,
        Phase::OpenSource,
        Phase::TargetProbe,
        Phase::InspectBasic,
        Phase::StreamCapture,
        Phase::CreateTarget,
        Phase::NamedStreamCopy,
        Phase::StreamVerify,
        Phase::ApplyBasic,
    ];

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static NANOS: [AtomicU64; PHASES.len()] = [const { AtomicU64::new(0) }; PHASES.len()];
    static CALLS: [AtomicU64; PHASES.len()] = [const { AtomicU64::new(0) }; PHASES.len()];
    static SESSION: Mutex<()> = Mutex::new(());

    pub(crate) fn time<T>(phase: Phase, body: impl FnOnce() -> T) -> T {
        if !ENABLED.load(Ordering::Acquire) {
            return body();
        }
        let started = Instant::now();
        let value = body();
        let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        NANOS[phase as usize].fetch_add(nanos, Ordering::AcqRel);
        CALLS[phase as usize].fetch_add(1, Ordering::AcqRel);
        value
    }

    /// One recording at a time; the recorder is process-wide.
    pub(crate) struct Session {
        _lock: MutexGuard<'static, ()>,
    }

    /// One phase's totals.
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Total {
        pub phase: Phase,
        pub calls: u64,
        pub nanos: u64,
    }

    impl Session {
        /// Clears the counters and starts recording.
        pub(crate) fn start() -> Self {
            let lock = SESSION.lock().unwrap_or_else(|poison| poison.into_inner());
            for index in 0..PHASES.len() {
                NANOS[index].store(0, Ordering::Release);
                CALLS[index].store(0, Ordering::Release);
            }
            ENABLED.store(true, Ordering::Release);
            Self { _lock: lock }
        }

        /// Stops recording and returns every phase's totals.
        pub(crate) fn finish(self) -> Vec<Total> {
            ENABLED.store(false, Ordering::Release);
            PHASES
                .iter()
                .map(|&phase| Total {
                    phase,
                    calls: CALLS[phase as usize].load(Ordering::Acquire),
                    nanos: NANOS[phase as usize].load(Ordering::Acquire),
                })
                .collect()
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            ENABLED.store(false, Ordering::Release);
        }
    }
}
