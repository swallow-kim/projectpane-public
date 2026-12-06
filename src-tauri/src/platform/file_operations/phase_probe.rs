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

    /// Where a copy job spends its time. Every phase is timed at one call
    /// site on the job thread, and no timed phase contains another, so their
    /// sum never counts the same interval twice.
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
        /// (c) The unnamed stream's 1 MiB Read/Write loop.
        DataCopy,
        /// (c) `sync_all` on each copied file before its outcome.
        TargetFlush,
        /// (d) `ReadDir::next` in the traversal.
        Enumerate,
        /// (d) `capture_source` of each child the traversal found.
        CaptureChild,
        /// (d) `guarded_io::open` of the source, including its identity recheck.
        OpenSource,
        /// (d) The occupied-target check.
        TargetProbe,
        /// (d) `inspect_basic` of the opened source.
        InspectBasic,
        /// (d) ADS inventory and stream handles before the copy.
        StreamCapture,
        /// (d) Creating the target relative to its parent, and its identity.
        CreateTarget,
        /// (d) Copying named streams.
        NamedStreamCopy,
        /// (d) Rechecking the source and target stream inventories after the copy.
        StreamVerify,
        /// (d) `apply_basic` on a file or a finished folder.
        ApplyBasic,
        /// `copy_entry` as a whole, including callbacks and handle closes. A
        /// container: never summed with the phases above.
        EntryTotal,
    }

    pub(crate) const PHASES: [Phase; 18] = [
        Phase::IntentSync,
        Phase::ResultSync,
        Phase::FinishSync,
        Phase::JournalAppend,
        Phase::Publish,
        Phase::DataCopy,
        Phase::TargetFlush,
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
        Phase::EntryTotal,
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
