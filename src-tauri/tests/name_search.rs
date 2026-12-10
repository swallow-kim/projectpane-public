//! File name search through the service and a real read worker process.
use projectpane_core::{
    domain::{
        CancelNameSearch, EntryKind, FaultCode, MAX_SEARCH_RESULTS, ReadNameSearch,
        SearchCapReason, SearchIdentity, SearchItem, SearchReply, SearchStatus, StartNameSearch,
    },
    services::NameSearch,
};
use std::{
    collections::HashSet,
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn service() -> NameSearch {
    NameSearch::new(
        env!("CARGO_BIN_EXE_projectpane-read-worker").into(),
        Duration::from_secs(8),
    )
}

fn identity(generation: u64) -> SearchIdentity {
    SearchIdentity {
        search_id: format!("search-{generation}"),
        generation,
    }
}

fn request(generation: u64, root: &Path, query: &str, exclude: &[&str]) -> StartNameSearch {
    StartNameSearch {
        identity: identity(generation),
        root: root.to_string_lossy().into_owned(),
        query: query.into(),
        exclude: exclude.iter().map(|name| (*name).to_owned()).collect(),
    }
}

fn tree(files: &[&str]) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    for file in files {
        let path = root.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"abc").unwrap();
    }
    root
}

fn many_files(folder: &Path, count: usize) {
    fs::create_dir_all(folder).unwrap();
    for index in 0..count {
        fs::write(folder.join(format!("file{index:04}.txt")), b"").unwrap();
    }
}

async fn read(search: &NameSearch, generation: u64, offset: usize) -> SearchReply {
    search
        .read(ReadNameSearch {
            identity: identity(generation),
            offset,
        })
        .await
        .unwrap()
}

/// Reads page after page, as the webview would, until the search has ended
/// and every match has arrived. Also returns how many replies said `running`.
async fn drain(
    search: &NameSearch,
    generation: u64,
    first: SearchReply,
) -> (SearchReply, Vec<SearchItem>, usize) {
    let started = Instant::now();
    let mut running = 0;
    let mut items = Vec::new();
    let mut reply = first;
    loop {
        assert_eq!(reply.identity, identity(generation));
        assert_eq!(reply.batch.offset, items.len());
        items.extend(reply.batch.items.iter().cloned());
        if reply.batch.status == SearchStatus::Running {
            running += 1;
        } else if items.len() == reply.batch.total {
            return (reply, items, running);
        }
        assert!(started.elapsed() < Duration::from_secs(30), "search hangs");
        if reply.batch.items.is_empty() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        reply = read(search, generation, items.len()).await;
    }
}

fn paths(items: &[SearchItem]) -> Vec<&str> {
    let mut paths: Vec<_> = items.iter().map(|item| item.path.as_str()).collect();
    paths.sort_unstable();
    paths
}

#[tokio::test]
async fn a_search_finds_names_below_the_root_and_skips_excluded_folders() {
    let root = tree(&[
        "보고서.txt",
        "src/최종 보고서.MD",
        "src/main.rs",
        "node_modules/pkg/보고서.js",
        "src/target/보고서.o",
    ]);
    let search = service();
    let first = search
        .start(request(
            1,
            root.path(),
            "보고서",
            &["node_modules", "TARGET"],
        ))
        .await
        .unwrap();
    let (last, items, _) = drain(&search, 1, first).await;
    assert_eq!(last.batch.status, SearchStatus::Complete);
    assert_eq!((last.batch.cap_reason, last.batch.fault), (None, None));
    assert_eq!(paths(&items), ["src\\최종 보고서.MD", "보고서.txt"]);
    let file = items.iter().find(|item| item.name == "보고서.txt").unwrap();
    assert_eq!((file.kind, file.size_bytes), (EntryKind::File, Some(3)));
    assert!(file.modified_at_ms.is_some());
    // node_modules, src, 보고서.txt, then main.rs, the .MD and target in src.
    assert_eq!(last.batch.visited, 6);
    assert_eq!(last.batch.skipped_directories, 0);

    let first = search
        .start(request(2, root.path(), "*.RS", &[]))
        .await
        .unwrap();
    let (_, items, _) = drain(&search, 2, first).await;
    assert_eq!(paths(&items), ["src\\main.rs"]);
    search.shutdown().await.unwrap();
}

#[tokio::test]
async fn matches_arrive_in_pages_of_one_search() {
    let root = tempfile::tempdir().unwrap();
    for folder in 0..3 {
        many_files(&root.path().join(format!("d{folder}")), 250);
    }
    let search = service();
    let first = search
        .start(request(1, root.path(), "file", &[]))
        .await
        .unwrap();
    let (last, items, _) = drain(&search, 1, first).await;
    assert_eq!(last.batch.status, SearchStatus::Complete);
    assert_eq!((items.len(), last.batch.visited), (750, 753));
    let ids: HashSet<_> = items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids.len(), 750);
    // No reply carries more than a page, and any offset can be read again.
    let again = read(&search, 1, 0).await;
    assert_eq!(again.batch.items.len(), 256);
    assert_eq!(again.batch.items, items[..256]);
    let tail = read(&search, 1, 700).await;
    assert_eq!(tail.batch.items, items[700..]);
    // An offset past the matches is refused and leaves the search readable.
    let past = search
        .read(ReadNameSearch {
            identity: identity(1),
            offset: 751,
        })
        .await;
    assert_eq!(past.unwrap_err().code, FaultCode::InvalidRequest);
    assert_eq!(read(&search, 1, 750).await.batch.total, 750);
    search.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_result_limit_is_reported_as_capped_never_as_complete() {
    let root = tempfile::tempdir().unwrap();
    many_files(&root.path().join("a"), 1_100);
    many_files(&root.path().join("b"), 1_100);
    let search = service();
    let first = search
        .start(request(1, root.path(), "file", &[]))
        .await
        .unwrap();
    let (last, items, _) = drain(&search, 1, first).await;
    assert_eq!(last.batch.status, SearchStatus::Capped);
    assert_eq!(last.batch.cap_reason, Some(SearchCapReason::ResultLimit));
    assert_eq!(items.len(), MAX_SEARCH_RESULTS);
    assert!(last.batch.visited < 2_202);
    search.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_new_search_ends_the_one_before_it() {
    let one = tree(&["one.txt"]);
    let two = tree(&["two.txt"]);
    let search = service();
    search
        .start(request(1, one.path(), "one", &[]))
        .await
        .unwrap();
    let first_worker = search.worker_pid().unwrap();
    let first = search
        .start(request(2, two.path(), "two", &[]))
        .await
        .unwrap();
    let second_worker = search.worker_pid().unwrap();
    assert_ne!(first_worker, second_worker);
    assert!(!process_runs(first_worker));
    // The replaced search answers nothing any more.
    let late = search
        .read(ReadNameSearch {
            identity: identity(1),
            offset: 0,
        })
        .await;
    assert_eq!(late.unwrap_err().code, FaultCode::StaleRequest);
    // Its cancel changes nothing for the current one.
    search
        .cancel(CancelNameSearch {
            identity: identity(1),
        })
        .await
        .unwrap();
    let (last, items, _) = drain(&search, 2, first).await;
    assert_eq!(last.batch.status, SearchStatus::Complete);
    assert_eq!(paths(&items), ["two.txt"]);
    // A start that arrives late, with an older generation, is refused.
    let stale = search.start(request(1, one.path(), "one", &[])).await;
    assert_eq!(stale.unwrap_err().code, FaultCode::StaleRequest);
    assert_eq!(search.worker_pid(), Some(second_worker));
    search.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancel_ends_the_worker_of_a_large_walk() {
    let root = tempfile::tempdir().unwrap();
    for folder in 0..40 {
        many_files(&root.path().join(format!("d{folder:02}")), 100);
    }
    let search = service();
    let first = search
        .start(request(1, root.path(), "no such name", &[]))
        .await
        .unwrap();
    assert_eq!(first.batch.total, 0);
    let worker = search.worker_pid().unwrap();
    let started = Instant::now();
    search
        .cancel(CancelNameSearch {
            identity: identity(1),
        })
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    // The walk is over with its process, whatever it was reading.
    assert!(!process_runs(worker));
    assert_eq!(search.worker_pid(), None);
    let after = read(&search, 1, 0).await;
    assert_eq!(after.batch.status, SearchStatus::Cancelled);
    assert!(after.batch.items.is_empty());
    assert!(after.batch.visited <= 40 * 101);
    // Cancelling again is harmless.
    search
        .cancel(CancelNameSearch {
            identity: identity(1),
        })
        .await
        .unwrap();
    search.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_root_that_cannot_be_read_fails_the_start() {
    let root = tree(&["file.txt"]);
    let search = service();
    let missing = search
        .start(request(1, &root.path().join("missing"), "a", &[]))
        .await;
    assert_eq!(missing.unwrap_err().code, FaultCode::NotFound);
    assert_eq!(search.worker_pid(), None);
    let failed = search
        .read(ReadNameSearch {
            identity: identity(1),
            offset: 0,
        })
        .await;
    assert_eq!(failed.unwrap_err().code, FaultCode::StaleRequest);
    let file = search
        .start(request(2, &root.path().join("file.txt"), "a", &[]))
        .await;
    assert_eq!(file.unwrap_err().code, FaultCode::InvalidPath);
    let relative = search
        .start(request(3, Path::new("relative"), "a", &[]))
        .await;
    assert_eq!(relative.unwrap_err().code, FaultCode::InvalidPath);
    // The service still works afterwards.
    let first = search
        .start(request(4, root.path(), "file", &[]))
        .await
        .unwrap();
    let (_, items, _) = drain(&search, 4, first).await;
    assert_eq!(paths(&items), ["file.txt"]);
    search.shutdown().await.unwrap();
}

#[tokio::test]
async fn bad_requests_are_refused_before_any_worker_starts() {
    let root = tree(&["file.txt"]);
    let search = service();
    let long = "q".repeat(257);
    let slash = ["a/b"];
    let cases: [(&str, &[&str]); 4] = [("", &[]), (&long, &[]), ("q\0", &[]), ("q", &slash)];
    for (query, exclude) in cases {
        let refused = search.start(request(1, root.path(), query, exclude)).await;
        assert_eq!(refused.unwrap_err().code, FaultCode::InvalidRequest);
        assert_eq!(search.worker_pid(), None);
    }
    let mut bad_identity = request(1, root.path(), "q", &[]);
    bad_identity.identity.search_id = "no spaces".into();
    assert_eq!(
        search.start(bad_identity).await.unwrap_err().code,
        FaultCode::InvalidRequest
    );
    // None of them used up generation 1.
    assert!(
        search
            .start(request(1, root.path(), "file", &[]))
            .await
            .is_ok()
    );
    search.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_reaps_the_worker_and_refuses_later_starts() {
    let root = tree(&["file.txt"]);
    let search = service();
    search
        .start(request(1, root.path(), "file", &[]))
        .await
        .unwrap();
    let worker = search.worker_pid().unwrap();
    search.shutdown().await.unwrap();
    assert!(!process_runs(worker));
    let refused = search.start(request(2, root.path(), "file", &[])).await;
    assert_eq!(refused.unwrap_err().code, FaultCode::Cancelled);
}

#[cfg(windows)]
fn process_runs(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    // SAFETY: the handle is checked, used for one wait and closed here.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return false;
        }
        let waited = WaitForSingleObject(process, 0);
        CloseHandle(process);
        waited == WAIT_TIMEOUT
    }
}

#[cfg(unix)]
fn process_runs(pid: u32) -> bool {
    // The service waits for its child, so a stopped worker leaves no entry.
    Path::new(&format!("/proc/{pid}")).exists()
}
