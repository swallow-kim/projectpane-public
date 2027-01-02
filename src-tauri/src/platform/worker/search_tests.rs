use super::*;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const UNLIMITED: Limits = Limits {
    visited: usize::MAX,
    results: usize::MAX,
};

fn absolute(path: &Path) -> AbsolutePath {
    AbsolutePath::new(path.to_string_lossy().into_owned()).unwrap()
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

/// Every match of a finished search, read a page at a time.
fn all_items(search: &Search) -> Vec<SearchItem> {
    let mut items = Vec::new();
    loop {
        let batch = search.read(items.len()).unwrap();
        if batch.items.is_empty() {
            assert_eq!(items.len(), batch.total);
            return items;
        }
        items.extend(batch.items);
    }
}

/// Walks on the calling thread and returns the finished search.
fn walked_with(
    root: &Path,
    query: &str,
    exclude: &[&str],
    limits: Limits,
    cancelled: bool,
) -> Search {
    let walk = Walk::new(root.into(), query, &names(exclude), limits);
    let search = Search {
        shared: walk.shared.clone(),
    };
    if cancelled {
        search.cancel();
    }
    walk.run(fs::read_dir(root).unwrap());
    search
}

fn walked(root: &Path, query: &str, exclude: &[&str]) -> (SearchBatch, Vec<SearchItem>) {
    let search = walked_with(root, query, exclude, UNLIMITED, false);
    (search.read(0).unwrap(), all_items(&search))
}

fn paths(items: &[SearchItem]) -> Vec<&str> {
    let mut paths: Vec<_> = items.iter().map(|item| item.path.as_str()).collect();
    paths.sort_unstable();
    paths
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

fn matches(query: &str, name: &str) -> bool {
    Matcher::new(query).matches(name, &mut String::new())
}

#[test]
fn a_plain_query_is_found_anywhere_in_the_name_ignoring_case() {
    assert!(matches("read", "README.md"));
    assert!(matches("ME.M", "readme.md"));
    assert!(matches("보고", "2024 분기 보고서.TXT"));
    assert!(matches("ÉTÉ", "l'été.txt"));
    assert!(matches("ΟΔΟΣ", "οδός οδος"));
    assert!(matches("σ", "ΟΔΟΣ"));
    assert!(!matches("보고서2", "보고서"));
    assert!(!matches("readme.txt", "readme.md"));
    // The folder a file is in is not part of its name.
    assert!(!matches("docs\\readme", "readme"));
}

#[test]
fn a_query_with_a_wildcard_must_fit_the_whole_name() {
    assert!(matches("*.TXT", "notes.txt"));
    assert!(matches("*.txt", "보고서.TXT"));
    assert!(!matches("*.txt", "notes.txt.bak"));
    assert!(matches("re?dme*", "README.md"));
    assert!(!matches("re?dme", "README.md"));
    assert!(matches("보?서*", "보고서 최종.hwp"));
    assert!(!matches("보?서", "보서"));
    assert!(matches("?", "가"));
    assert!(!matches("?", "가나"));
    assert!(matches("*", "anything at all"));
    assert!(matches("a*b*c", "a-b-b-c"));
    assert!(!matches("a*b*c", "a-b-b-d"));
    assert!(matches("**a", "bba"));
    assert!(!matches("a*", "ba"));
    assert!(matches("*a*", "ba"));
}

#[test]
fn files_and_folders_match_and_carry_a_backslash_path_from_the_root() {
    let root = tree(&[
        "보고서.txt",
        "src/보고서 초안.md",
        "src/deep/REPORT 보고서",
        "src/other.rs",
    ]);
    fs::create_dir(root.path().join("src").join("보고서 모음")).unwrap();
    let (batch, items) = walked(root.path(), "보고서", &[]);
    assert_eq!(batch.status, SearchStatus::Complete);
    assert_eq!((batch.cap_reason, batch.fault), (None, None));
    assert_eq!(batch.total, 4);
    // src, 보고서.txt, then the four entries of src, then the one of deep.
    assert_eq!(batch.visited, 7);
    assert_eq!(batch.skipped_directories, 0);
    assert_eq!(
        paths(&items),
        [
            "src\\deep\\REPORT 보고서",
            "src\\보고서 모음",
            "src\\보고서 초안.md",
            "보고서.txt",
        ]
    );
    // Breadth first: the root's own match comes before any below it.
    assert_eq!(items[0].path, "보고서.txt");
    assert_eq!(items[3].path, "src\\deep\\REPORT 보고서");
    let file = &items[0];
    assert_eq!(
        (file.name.as_str(), file.kind, file.size_bytes),
        ("보고서.txt", EntryKind::File, Some(3))
    );
    assert!(file.modified_at_ms.is_some());
    let folder = items
        .iter()
        .find(|item| item.name == "보고서 모음")
        .unwrap();
    assert_eq!((folder.kind, folder.size_bytes), (EntryKind::Folder, None));
    let ids: Vec<_> = items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["r-0", "r-1", "r-2", "r-3"]);
}

#[test]
fn a_wildcard_search_walks_the_tree_too() {
    let root = tree(&["a.TXT", "x/b.txt", "x/y/c.txt.bak", "x/y/d.md"]);
    let (batch, items) = walked(root.path(), "*.txt", &[]);
    assert_eq!(batch.status, SearchStatus::Complete);
    assert_eq!(paths(&items), ["a.TXT", "x\\b.txt"]);
}

#[test]
fn excluded_folder_names_are_skipped_at_any_depth_ignoring_case() {
    let root = tree(&[
        "hit.txt",
        "node_modules/hit.js",
        "app/Node_Modules/pkg/hit.js",
        "app/src/hit.rs",
        "app/src/.git/hit",
        "app/src/node_modules.txt",
    ]);
    // A file with an excluded name is still a file.
    fs::write(root.path().join("app").join(".git"), b"gitdir: x").unwrap();
    let (batch, items) = walked(root.path(), "*", &["node_modules", ".GIT"]);
    assert_eq!(batch.status, SearchStatus::Complete);
    assert_eq!(
        paths(&items),
        [
            "app",
            "app\\.git",
            "app\\src",
            "app\\src\\hit.rs",
            "app\\src\\node_modules.txt",
            "hit.txt",
        ]
    );
    // Without the list every folder is entered.
    let (_, everything) = walked(root.path(), "hit", &[]);
    assert_eq!(everything.len(), 5);
}

/// A junction (Windows) or symbolic link (elsewhere) `link` to `target`.
/// `false` when this environment cannot make one.
fn link_folder(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[test]
fn a_junction_is_listed_but_never_entered() {
    let outside = tree(&["secret-match.txt", "inner/secret-match.txt"]);
    let root = tree(&["real/match.txt"]);
    if !link_folder(&root.path().join("match-link"), outside.path())
        // A link back to the root would never end if it were followed.
        || !link_folder(&root.path().join("real").join("loop"), root.path())
    {
        eprintln!("skipped: this environment cannot create a folder link");
        return;
    }
    let (batch, items) = walked(root.path(), "match", &[]);
    assert_eq!(batch.status, SearchStatus::Complete);
    assert_eq!(paths(&items), ["match-link", "real\\match.txt"]);
    let link = items.iter().find(|item| item.name == "match-link").unwrap();
    assert_eq!(link.kind, EntryKind::Link);
    // real, match-link, then match.txt and loop inside real: nothing behind a link.
    assert_eq!(batch.visited, 4);
    assert_eq!(batch.skipped_directories, 0);
}

#[test]
fn the_result_limit_ends_the_walk_as_capped() {
    let root = tempfile::tempdir().unwrap();
    many_files(root.path(), 20);
    let limits = Limits {
        visited: usize::MAX,
        results: 5,
    };
    let search = walked_with(root.path(), "file", &[], limits, false);
    let batch = search.read(0).unwrap();
    assert_eq!(batch.status, SearchStatus::Capped);
    assert_eq!(batch.cap_reason, Some(SearchCapReason::ResultLimit));
    assert_eq!((batch.total, batch.items.len()), (5, 5));
    // It stopped at the fifth match instead of reading on.
    assert_eq!(batch.visited, 5);
}

#[test]
fn the_visited_limit_ends_the_walk_as_capped() {
    let root = tempfile::tempdir().unwrap();
    many_files(&root.path().join("a"), 12);
    many_files(&root.path().join("b"), 12);
    let limits = Limits {
        visited: 10,
        results: usize::MAX,
    };
    let search = walked_with(root.path(), "no such name", &[], limits, false);
    let batch = search.read(0).unwrap();
    assert_eq!(batch.status, SearchStatus::Capped);
    assert_eq!(batch.cap_reason, Some(SearchCapReason::VisitedLimit));
    assert_eq!((batch.total, batch.visited), (0, 10));
    // Both limits at once: the one reached first is named.
    let both = Limits {
        visited: 10,
        results: 3,
    };
    let first = walked_with(root.path(), "file", &[], both, false)
        .read(0)
        .unwrap();
    assert_eq!(first.cap_reason, Some(SearchCapReason::ResultLimit));
    assert_eq!((first.total, first.visited), (3, 5));
}

#[test]
fn a_tree_of_exactly_the_visited_limit_is_complete_not_capped() {
    let root = tempfile::tempdir().unwrap();
    many_files(&root.path().join("a"), 9);
    let exact = Limits {
        visited: 10,
        results: usize::MAX,
    };
    let batch = walked_with(root.path(), "file", &[], exact, false)
        .read(0)
        .unwrap();
    assert_eq!(batch.status, SearchStatus::Complete);
    assert_eq!((batch.total, batch.visited), (9, 10));
    let one_less = Limits {
        visited: 9,
        results: usize::MAX,
    };
    let capped = walked_with(root.path(), "file", &[], one_less, false)
        .read(0)
        .unwrap();
    assert_eq!(capped.status, SearchStatus::Capped);
}

#[test]
fn the_product_limits_are_the_approved_values() {
    assert_eq!(
        (Limits::PRODUCT.visited, Limits::PRODUCT.results),
        (50_000, 2_000)
    );
    assert_eq!((MAX_SEARCH_VISITED, MAX_SEARCH_RESULTS), (50_000, 2_000));
}

#[test]
fn a_cancel_is_seen_before_the_next_folder_is_read() {
    let root = tree(&["a.txt", "b.txt", "sub/c.txt", "sub/d.txt"]);
    let search = walked_with(root.path(), "txt", &[], UNLIMITED, true);
    let batch = search.read(0).unwrap();
    assert_eq!(batch.status, SearchStatus::Cancelled);
    assert_eq!((batch.cap_reason, batch.fault), (None, None));
    // The open root was finished (3 entries); `sub` was never read.
    assert_eq!((batch.visited, batch.total), (3, 2));
}

#[test]
fn a_cancel_is_seen_inside_one_large_folder() {
    let root = tempfile::tempdir().unwrap();
    many_files(root.path(), 700);
    let search = walked_with(root.path(), "file", &[], UNLIMITED, true);
    let batch = search.read(0).unwrap();
    assert_eq!(batch.status, SearchStatus::Cancelled);
    assert_eq!(batch.visited, CANCEL_CHECK_INTERVAL);
    assert!(batch.total < 700);
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn dropping_a_search_stops_its_thread() {
    let root = tempfile::tempdir().unwrap();
    for folder in 0..40 {
        many_files(&root.path().join(format!("d{folder:02}")), 50);
    }
    let search = Search::start(absolute(root.path()), "file", &[], UNLIMITED).unwrap();
    let shared = search.shared.clone();
    drop(search);
    // The walk thread holds the only other reference and lets go when it ends.
    wait_until("the walk thread ends", || Arc::strong_count(&shared) == 1);
    let end = shared
        .results
        .gathered()
        .end
        .as_ref()
        .map(|ended| ended.end);
    // Either the cancel was seen, or the walk was already through.
    assert!(
        matches!(end, Some(End::Cancelled | End::Complete)),
        "{end:?}"
    );
    if end == Some(End::Cancelled) {
        assert!(shared.results.visited.load(Ordering::Acquire) < 40 * 51);
    }
}

fn open(listing: &mut Listing, root: &Path, query: &str) -> Result<WorkerResponse, Fault> {
    listing.respond(Request::SearchOpen {
        path: root.to_string_lossy().into_owned(),
        query: query.into(),
        exclude: Vec::new(),
    })
}

fn read(listing: &mut Listing, offset: usize) -> SearchBatch {
    match listing.respond(Request::SearchRead { offset }).unwrap() {
        WorkerResponse::Search(batch) => batch,
        other => panic!("{other:?}"),
    }
}

fn finished(listing: &mut Listing) -> SearchBatch {
    let mut batch = read(listing, 0);
    wait_until("the search ends", || {
        batch = read(listing, 0);
        batch.status != SearchStatus::Running
    });
    batch
}

#[test]
fn a_new_search_in_the_worker_cancels_the_one_before_it() {
    let first = tree(&["one.txt", "sub/one-more.txt"]);
    let second = tree(&["two.txt"]);
    let mut listing = Listing::default();
    assert!(matches!(
        open(&mut listing, first.path(), "one"),
        Ok(WorkerResponse::Search(_))
    ));
    let replaced = listing.search.as_ref().unwrap().shared.clone();
    open(&mut listing, second.path(), "two").unwrap();
    assert!(replaced.cancel.load(Ordering::Acquire));
    wait_until("the replaced walk ends", || {
        Arc::strong_count(&replaced) == 1
    });
    let batch = finished(&mut listing);
    assert_eq!(batch.status, SearchStatus::Complete);
    assert_eq!(paths(&batch.items), ["two.txt"]);
}

#[test]
fn a_root_that_cannot_be_read_is_the_start_requests_fault() {
    let root = tree(&["file.txt"]);
    let mut listing = Listing::default();
    let code = |result: Result<WorkerResponse, Fault>| result.unwrap_err().code;
    assert_eq!(
        code(open(&mut listing, &root.path().join("missing"), "a")),
        FaultCode::NotFound
    );
    assert_eq!(
        code(open(&mut listing, &root.path().join("file.txt"), "a")),
        FaultCode::InvalidPath
    );
    assert_eq!(
        code(open(&mut listing, Path::new("relative"), "a")),
        FaultCode::InvalidPath
    );
    // No search was left behind by the failures.
    assert_eq!(
        listing
            .respond(Request::SearchRead { offset: 0 })
            .unwrap_err()
            .code,
        FaultCode::InvalidRequest
    );
}

#[test]
fn the_worker_refuses_bad_terms_and_offsets() {
    let root = tree(&["file.txt"]);
    let mut listing = Listing::default();
    let mut refused = |query: &str, exclude: &[&str]| {
        listing
            .respond(Request::SearchOpen {
                path: root.path().to_string_lossy().into_owned(),
                query: query.into(),
                exclude: names(exclude),
            })
            .unwrap_err()
            .code
    };
    assert_eq!(refused("", &[]), FaultCode::InvalidRequest);
    assert_eq!(refused(&"q".repeat(257), &[]), FaultCode::InvalidRequest);
    assert_eq!(refused("q\0", &[]), FaultCode::InvalidRequest);
    assert_eq!(refused("q", &["a\\b"]), FaultCode::InvalidRequest);
    assert_eq!(refused("q", &[".."]), FaultCode::InvalidRequest);
    open(&mut listing, root.path(), "file").unwrap();
    let batch = finished(&mut listing);
    assert_eq!(batch.total, 1);
    assert_eq!(read(&mut listing, 1).items.len(), 0);
    assert_eq!(
        listing
            .respond(Request::SearchRead { offset: 2 })
            .unwrap_err()
            .code,
        FaultCode::InvalidRequest
    );
}

fn found(index: usize) -> Found {
    let path = format!("폴더\\match-{index:04}.txt");
    Found {
        name_start: "폴더\\".len(),
        path: path.into_boxed_str(),
        kind: EntryKind::File,
        modified_at_ms: None,
        size_bytes: Some(index as u64),
        entry_id: None,
    }
}

#[test]
fn matches_are_read_in_pages_while_the_walk_is_still_running() {
    let search = Search {
        shared: Arc::default(),
    };
    search
        .shared
        .results
        .gathered()
        .results
        .extend((0..300).map(found));
    search
        .shared
        .results
        .visited
        .store(1_000, Ordering::Release);
    let first = search.read(0).unwrap();
    assert_eq!(first.status, SearchStatus::Running);
    assert_eq!(
        (first.offset, first.items.len(), first.total, first.visited),
        (0, SEARCH_PAGE_SIZE, 300, 1_000)
    );
    assert_eq!(first.items[0].name, "match-0000.txt");
    assert_eq!(first.items[0].path, "폴더\\match-0000.txt");
    let second = search.read(first.items.len()).unwrap();
    assert_eq!((second.offset, second.items.len()), (256, 44));
    assert_eq!(second.items[0].id, "r-256");
    // Nothing new yet: an empty page, still running.
    let idle = search.read(300).unwrap();
    assert_eq!((idle.items.len(), idle.status), (0, SearchStatus::Running));
    // The walk goes on; the next read continues where the caller stopped.
    search
        .shared
        .results
        .gathered()
        .results
        .extend((300..310).map(found));
    search.shared.results.end(End::Complete);
    let last = search.read(300).unwrap();
    assert_eq!(
        (last.items.len(), last.total, last.status),
        (10, 310, SearchStatus::Complete)
    );
    assert_eq!(last.items[9].id, "r-309");
    assert!(first.validate(0).is_ok() && last.validate(300).is_ok());
}

/// Whoever gives a search up can read it while its walk still goes on.
#[test]
fn nothing_changes_any_more_after_the_end() {
    let results = Results::default();
    results.visit(7);
    results.skip();
    assert_eq!(results.add(found(0), 10), None);
    results.end(End::Cancelled);
    let ended = results.page(0).unwrap();

    results.visit(9);
    results.skip();
    assert_eq!(results.add(found(1), 10), Some(End::Cancelled));
    results.end_after(5, End::Complete);

    assert_eq!(results.page(0).unwrap(), ended);
    assert_eq!(ended.status, SearchStatus::Cancelled);
    assert_eq!(
        (ended.total, ended.visited, ended.skipped_directories),
        (1, 7, 1)
    );
}

/// Some were told that do not count in the end.
#[test]
fn a_walk_can_say_how_many_entries_count() {
    let results = Results::default();
    results.visit(50_000);

    results.end_after(40_013, End::Complete);

    assert_eq!(results.page(0).unwrap().visited, 40_013);
}

#[test]
fn a_page_stays_inside_one_reply_frame() {
    let search = Search {
        shared: Arc::default(),
    };
    let long = "가".repeat(10_000);
    search
        .shared
        .results
        .gathered()
        .results
        .extend((0..40).map(|index| Found {
            name_start: 0,
            path: format!("{long}{index}").into_boxed_str(),
            kind: EntryKind::File,
            modified_at_ms: None,
            size_bytes: None,
            entry_id: None,
        }));
    search.shared.results.end(End::Complete);
    let mut offset = 0;
    let mut pages = 0;
    while offset < 40 {
        let batch = search.read(offset).unwrap();
        assert!(!batch.items.is_empty());
        let reply: Result<WorkerResponse, Fault> = Ok(WorkerResponse::Search(batch.clone()));
        assert!(serde_json::to_vec(&reply).unwrap().len() < MAX_FRAME);
        offset += batch.items.len();
        pages += 1;
    }
    assert!(pages > 1);
}

#[test]
fn a_search_reply_survives_the_untagged_worker_wire() {
    for end in [
        None,
        Some(End::Complete),
        Some(End::Capped(SearchCapReason::VisitedLimit)),
        Some(End::Cancelled),
        Some(End::Failed(FaultCode::ResourceLimit)),
    ] {
        let search = Search {
            shared: Arc::default(),
        };
        search.shared.results.gathered().results.push(found(0));
        if let Some(end) = end {
            search.shared.results.end(end);
        }
        let sent = search.read(0).unwrap();
        let wire: Result<WorkerResponse, Fault> = Ok(WorkerResponse::Search(sent.clone()));
        let back: Result<WorkerResponse, Fault> =
            serde_json::from_slice(&serde_json::to_vec(&wire).unwrap()).unwrap();
        let Ok(WorkerResponse::Search(received)) = back else {
            panic!("{end:?} did not come back as a search reply");
        };
        assert_eq!(received, sent);
        assert!(
            WorkerResponse::Search(received)
                .validate(&Request::SearchRead { offset: 0 })
                .is_ok()
        );
    }
}

/// Makes `folder` unreadable until the returned guard drops. `None` when
/// this environment cannot (for example when running as root).
#[cfg(windows)]
fn block_reading(folder: &Path) -> Option<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    // Held open with no sharing, so no other open of the folder succeeds.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .ok()?;
    fs::read_dir(folder).is_err().then_some(held)
}

#[cfg(unix)]
fn block_reading(folder: &Path) -> Option<impl Drop> {
    use std::os::unix::fs::PermissionsExt;
    struct Restore(std::path::PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }
    fs::set_permissions(folder, fs::Permissions::from_mode(0o000)).ok()?;
    let restore = Restore(folder.to_owned());
    fs::read_dir(folder).is_err().then_some(restore)
}

#[test]
fn a_folder_that_cannot_be_read_is_counted_and_the_walk_goes_on() {
    let root = tree(&["a/hit.txt", "locked/hit.txt", "z/hit.txt"]);
    let Some(_blocked) = block_reading(&root.path().join("locked")) else {
        eprintln!("skipped: this environment cannot make a folder unreadable");
        return;
    };
    let (batch, items) = walked(root.path(), "hit", &[]);
    assert_eq!(batch.status, SearchStatus::Complete);
    assert_eq!(batch.skipped_directories, 1);
    assert_eq!(paths(&items), ["a\\hit.txt", "z\\hit.txt"]);
}
