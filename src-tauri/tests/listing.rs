use projectpane_core::domain::FaultCode;
use projectpane_core::{
    domain::{BATCH_SIZE, Identity, ListingView, Request, SortColumn, SortDirection},
    platform::worker::Listing,
    services::Broker,
};
use std::{fs, time::Duration};
use tempfile::tempdir;

fn identity(pane: usize, generation: u64) -> Identity {
    Identity {
        pane,
        tab_id: format!("tab-{pane}"),
        request_id: format!("request-{pane}-{generation}"),
        generation,
    }
}
fn broker() -> Broker {
    Broker::new(
        env!("CARGO_BIN_EXE_projectpane-read-worker").into(),
        Duration::from_secs(8),
    )
}

#[tokio::test]
async fn batches_windows_and_unicode_are_lossless_in_read_only_fixture() {
    let dir = tempdir().unwrap();
    for i in 0..600 {
        fs::write(
            dir.path().join(format!("한글 space 🧪 {i}.txt")),
            b"unchanged",
        )
        .unwrap();
    }
    fs::create_dir(dir.path().join("folder")).unwrap();
    let broker = broker();
    let id = identity(0, 1);
    let first = broker
        .start(id.clone(), dir.path().to_string_lossy().into())
        .await
        .unwrap();
    assert_eq!(first.batch.entries.len(), BATCH_SIZE);
    assert!(!first.batch.complete);
    loop {
        let result = broker.read(id.clone(), None).await.unwrap();
        assert!(result.batch.entries.len() <= BATCH_SIZE);
        if result.batch.complete {
            assert_eq!(result.batch.total, 601);
            break;
        }
    }
    let mut names = Vec::new();
    for offset in (0..601).step_by(BATCH_SIZE) {
        names.extend(
            broker
                .read(id.clone(), Some(offset))
                .await
                .unwrap()
                .batch
                .entries
                .into_iter()
                .map(|e| e.name),
        );
    }
    let window = broker.read(id.clone(), Some(0)).await.unwrap();
    assert_eq!(window.batch.entries[0].name, "folder");
    let anchor = broker
        .locate(id.clone(), first.batch.entries[0].id.clone())
        .await
        .unwrap();
    let anchored = broker.read(id.clone(), anchor.index).await.unwrap();
    assert_eq!(anchored.batch.entries[0].id, first.batch.entries[0].id);
    assert_eq!(names.len(), 601);
    assert!(names.contains(&"한글 space 🧪 599.txt".to_string()));
    broker.cancel(&id).await.unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 601);
    assert_eq!(
        fs::read(dir.path().join("한글 space 🧪 599.txt")).unwrap(),
        b"unchanged"
    );
}

#[tokio::test]
async fn replacement_rejects_old_results_and_old_cancellation_is_harmless() {
    let dir = tempdir().unwrap();
    let broker = broker();
    let a = identity(0, 1);
    let c = identity(0, 3);
    broker
        .start(a.clone(), dir.path().to_string_lossy().into())
        .await
        .unwrap();
    broker
        .start(c.clone(), dir.path().to_string_lossy().into())
        .await
        .unwrap();
    assert_eq!(
        broker.read(a.clone(), None).await.unwrap_err().code,
        FaultCode::StaleRequest
    );
    broker.cancel(&a).await.unwrap();
    assert!(
        broker
            .read(c.clone(), Some(0))
            .await
            .unwrap()
            .batch
            .complete
    );
    assert_eq!(
        broker
            .start(identity(0, 2), dir.path().to_string_lossy().into())
            .await
            .unwrap_err()
            .code,
        FaultCode::StaleRequest
    );
    broker.cancel(&c).await.unwrap();
}

#[tokio::test]
async fn errors_are_not_empty_folders_and_worker_capacity_is_four() {
    let dir = tempdir().unwrap();
    let broker = broker();
    assert_eq!(
        broker
            .start(
                identity(0, 1),
                dir.path().join("missing").to_string_lossy().into()
            )
            .await
            .unwrap_err()
            .code,
        FaultCode::NotFound
    );
    assert_eq!(
        broker
            .start(identity(4, 1), dir.path().to_string_lossy().into())
            .await
            .unwrap_err()
            .code,
        FaultCode::InvalidRequest
    );
    assert_eq!(
        broker
            .start(identity(0, 2), "relative".into())
            .await
            .unwrap_err()
            .code,
        FaultCode::InvalidPath
    );
    for pane in 0..4 {
        let result = broker
            .start(identity(pane, 3), dir.path().to_string_lossy().into())
            .await
            .unwrap();
        assert!(result.batch.complete);
        assert_eq!(result.batch.total, 0);
    }
    for pane in 0..4 {
        broker.cancel(&identity(pane, 3)).await.unwrap();
    }
}

/// The entry ids of every entry the listing of `id` holds, in listing order.
async fn listed_ids(broker: &Broker, id: &Identity, total: usize) -> Vec<String> {
    while !broker.read(id.clone(), None).await.unwrap().batch.complete {}
    let mut ids = Vec::new();
    for offset in (0..total).step_by(BATCH_SIZE) {
        let page = broker.read(id.clone(), Some(offset)).await.unwrap();
        ids.extend(page.batch.entries.into_iter().map(|entry| entry.id));
    }
    assert_eq!(ids.len(), total);
    ids
}

#[tokio::test]
async fn resolve_selection_matches_one_by_one() {
    let dir = tempdir().unwrap();
    for i in 0..5 {
        fs::write(dir.path().join(format!("한글 {i}.txt")), b"unchanged").unwrap();
    }
    let broker = broker();
    let id = identity(0, 1);
    let first = broker
        .start(id.clone(), dir.path().to_string_lossy().into())
        .await
        .unwrap();
    assert!(first.batch.complete);
    let ids = listed_ids(&broker, &id, 5).await;
    let mut one_by_one = Vec::new();
    for entry_id in &ids {
        let target = broker
            .resolve_activation(&id, entry_id.clone())
            .await
            .unwrap();
        one_by_one.push((target.kind, target.path));
    }
    let batched: Vec<_> = broker
        .resolve_selection(&id, ids)
        .await
        .unwrap()
        .into_iter()
        .map(|target| (target.kind, target.path))
        .collect();
    assert_eq!(batched, one_by_one);
    broker.cancel(&id).await.unwrap();
}

/// The Windows menu built when the app menu opens resolves the selection in the
/// worker the next command needs: Delete or Open chosen right then must wait
/// for it, not fail as `Busy`.
#[tokio::test]
async fn a_request_waits_for_a_selection_resolved_ahead() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), b"unchanged").unwrap();
    let broker = broker();
    let id = identity(0, 1);
    broker
        .start(id.clone(), dir.path().to_string_lossy().into())
        .await
        .unwrap();
    let ids = listed_ids(&broker, &id, 1).await;
    for _ in 0..20 {
        // Polled in this order: the first takes the worker, the second waits.
        let (ahead, target) = tokio::join!(
            broker.resolve_ahead(&id, ids.clone()),
            broker.resolve_activation(&id, ids[0].clone()),
        );
        assert_eq!(ahead.unwrap()[0].path, target.unwrap().path);
    }
    // The other way around the early one gives way.
    let (target, ahead) = tokio::join!(
        broker.resolve_activation(&id, ids[0].clone()),
        broker.resolve_ahead(&id, ids.clone()),
    );
    target.unwrap();
    assert_eq!(ahead.unwrap_err().code, FaultCode::Busy);
    broker.cancel(&id).await.unwrap();
}

#[tokio::test]
async fn resolve_selection_handles_more_than_one_batch() {
    let dir = tempdir().unwrap();
    let other = tempdir().unwrap();
    for i in 0..300 {
        fs::write(dir.path().join(format!("file-{i:03}.txt")), b"unchanged").unwrap();
    }
    fs::write(other.path().join("ghost.txt"), b"elsewhere").unwrap();
    let broker = broker();
    // An id that names no entry of the selection's folder.
    let ghost = identity(1, 1);
    let reply = broker
        .start(ghost.clone(), other.path().to_string_lossy().into())
        .await
        .unwrap();
    let missing = reply.batch.entries[0].id.clone();
    broker.cancel(&ghost).await.unwrap();
    let id = identity(0, 1);
    broker
        .start(id.clone(), dir.path().to_string_lossy().into())
        .await
        .unwrap();
    // Reversed, so the reply order can only come from the request.
    let mut ids = listed_ids(&broker, &id, 300).await;
    ids.reverse();
    let paths: Vec<_> = broker
        .resolve_selection(&id, ids.clone())
        .await
        .unwrap()
        .into_iter()
        .map(|target| target.path)
        .collect();
    let expected: Vec<_> = (0..300)
        .rev()
        .map(|i| {
            dir.path()
                .join(format!("file-{i:03}.txt"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(paths, expected);
    ids[200] = missing;
    assert!(broker.resolve_selection(&id, ids).await.is_err());
    broker.cancel(&id).await.unwrap();
}

#[tokio::test]
async fn find_prefix_moves_through_the_view_and_wraps_around() {
    let dir = tempdir().unwrap();
    for name in ["apple", "Avocado", "banana"] {
        fs::write(dir.path().join(name), b"unchanged").unwrap();
    }
    let broker = broker();
    let id = identity(0, 1);
    let first = broker
        .start(id.clone(), dir.path().to_string_lossy().into())
        .await
        .unwrap();
    // Three entries fit the first batch, so no wait loop is needed.
    assert!(first.batch.complete);
    let names: Vec<_> = first
        .batch
        .entries
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(names, ["apple", "Avocado", "banana"]);
    let position = |name: &str| names.iter().position(|n| *n == name).unwrap();
    let find = |prefix: &str, after: Option<usize>| broker.find(id.clone(), prefix.into(), after);
    let apple = find("a", None).await.unwrap();
    assert_eq!(apple.identity, id);
    assert_eq!(apple.revision, first.batch.revision);
    assert_eq!(apple.index, Some(position("apple")));
    assert_eq!(
        apple.entry_id.as_deref(),
        Some(first.batch.entries[position("apple")].id.as_str())
    );
    let avocado = find("a", apple.index).await.unwrap();
    assert_eq!(avocado.index, Some(position("Avocado")));
    assert_eq!(
        avocado.entry_id.as_deref(),
        Some(first.batch.entries[position("Avocado")].id.as_str())
    );
    // Past the last match the search starts again from the top.
    let wrapped = find("A", avocado.index).await.unwrap();
    assert_eq!(wrapped.index, Some(position("apple")));
    let missing = find("z", None).await.unwrap();
    assert_eq!((missing.index, missing.entry_id), (None, None));
    assert_eq!(missing.revision, first.batch.revision);
    assert_eq!(
        find("", None).await.unwrap_err().code,
        FaultCode::InvalidRequest
    );
    // A refused request leaves the worker serving the same listing.
    assert_eq!(
        find("b", None).await.unwrap().index,
        Some(position("banana"))
    );
    broker.cancel(&id).await.unwrap();
}

#[test]
fn find_prefix_follows_the_sorted_and_filtered_view() {
    let dir = tempdir().unwrap();
    for name in [
        "apple",
        "Avocado",
        "banana",
        "apricot.txt",
        "Éclair",
        "한글.txt",
    ] {
        fs::write(dir.path().join(name), b"unchanged").unwrap();
    }
    let mut listing = Listing::default();
    let opened = listing
        .handle(Request::Open {
            track_changes: false,
            path: dir.path().to_string_lossy().into(),
            view: ListingView {
                sort: SortColumn::Name,
                direction: SortDirection::Desc,
                folders_first: true,
                filter: "o".into(),
            },
        })
        .unwrap();
    let names: Vec<_> = opened.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["Avocado", "apricot.txt"]);
    let found = listing.find_prefix("a", None).unwrap();
    assert_eq!(found.index, Some(0));
    assert_eq!(
        found.entry_id.as_deref(),
        Some(opened.entries[0].id.as_str())
    );
    assert_eq!(listing.find_prefix("a", Some(0)).unwrap().index, Some(1));
    assert_eq!(listing.find_prefix("AP", Some(1)).unwrap().index, Some(1));
    // Filtered out: not found, even though the folder has it.
    let banana = listing.find_prefix("b", None).unwrap();
    assert_eq!((banana.index, banana.entry_id), (None, None));
    // An index past the view starts from the top.
    assert_eq!(listing.find_prefix("a", Some(7)).unwrap().index, Some(0));
    listing
        .handle(Request::SetView {
            view: ListingView::default(),
        })
        .unwrap();
    assert_eq!(listing.find_prefix("é", None).unwrap().index, Some(4));
    assert_eq!(listing.find_prefix("한", None).unwrap().index, Some(5));
    for prefix in [String::new(), "a".repeat(65)] {
        assert_eq!(
            listing.find_prefix(&prefix, None).unwrap_err().code,
            FaultCode::InvalidRequest
        );
    }
    assert_eq!(
        listing.find_prefix(&"가".repeat(64), None).unwrap().index,
        None
    );
    // Only the wire reply carries a found entry; `handle` answers with batches.
    assert_eq!(
        listing
            .handle(Request::FindPrefix {
                prefix: "a".into(),
                after: None
            })
            .unwrap_err()
            .code,
        FaultCode::InvalidRequest
    );
}

#[test]
fn invalid_window_limits_are_rejected() {
    let mut listing = Listing::default();
    assert_eq!(
        listing
            .handle(Request::Window {
                offset: 0,
                limit: BATCH_SIZE + 1
            })
            .unwrap_err()
            .code,
        FaultCode::InvalidRequest
    );
}

#[test]
fn long_root_lists_100k_and_overflow_is_explicit() {
    use projectpane_core::domain::MAX_ENTRIES;
    let dir = tempdir().unwrap();
    // Above the 93-byte root that previously stopped at 81,628 entries, while
    // keeping individual Windows paths below MAX_PATH for this regression.
    let root = dir.path().join("long-root-".repeat(10));
    fs::create_dir(&root).unwrap();
    for i in 0..MAX_ENTRIES {
        let path = root.join(format!("{i:06}-한글.txt"));
        if i % 10 == 0 {
            fs::create_dir(path).unwrap();
        } else {
            fs::File::create(path).unwrap();
        }
    }
    let mut listing = Listing::default();
    for overflow in [false, true] {
        if overflow {
            fs::File::create(root.join("overflow.txt")).unwrap();
        }
        let mut batch = listing
            .handle(Request::Open {
                track_changes: false,
                view: Default::default(),
                path: root.to_string_lossy().into(),
            })
            .unwrap();
        let mut names = std::collections::HashSet::new();
        let mut folders = 0;
        while !batch.complete {
            assert!(batch.entries.len() <= BATCH_SIZE);
            batch = listing.handle(Request::Advance).unwrap();
        }
        for offset in (0..MAX_ENTRIES).step_by(BATCH_SIZE) {
            let page = listing
                .handle(Request::Window {
                    offset,
                    limit: BATCH_SIZE,
                })
                .unwrap();
            for e in &page.entries {
                assert!(names.insert(e.name.clone()));
                folders += usize::from(e.kind == projectpane_core::domain::EntryKind::Folder);
            }
        }
        assert_eq!(batch.total, MAX_ENTRIES);
        assert_eq!(names.len(), MAX_ENTRIES);
        assert_eq!(batch.capped, overflow);
        assert_eq!(
            batch.cap_reason.as_deref(),
            overflow.then_some("entry_limit")
        );
        assert!(batch.snapshot_bytes < 10 * 1024 * 1024);
        if !overflow {
            assert_eq!(folders, 10_000);
            assert!(names.contains("099999-한글.txt"));
        }
        let end = listing
            .handle(Request::Window {
                offset: 99_840,
                limit: BATCH_SIZE,
            })
            .unwrap();
        assert_eq!(end.entries.len(), 160);
        assert_eq!(
            listing.locate(&end.entries[159].id).unwrap().index,
            Some(99_999)
        );
    }
}

#[cfg(unix)]
#[path = "listing/unix.rs"]
mod unix;

/// Entering junctions and opening links (Windows; junctions need no
/// administrator rights, symbolic links do unless Developer Mode is on).
#[cfg(windows)]
mod links {
    use super::{broker, identity};
    use projectpane_core::{
        domain::{ActivationKind, Entry, EntryKind, FaultCode, Identity, LaunchVerb},
        services::Broker,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        process::{Command, Stdio},
    };
    use tempfile::{TempDir, tempdir};

    /// A folder `target` holding two files and, next to it, a junction `link` to it.
    struct Fixture {
        root: TempDir,
        target: PathBuf,
        link: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempdir().unwrap();
            let target = root.path().join("target");
            fs::create_dir(&target).unwrap();
            for name in ["first.txt", "한글 second.txt"] {
                fs::write(target.join(name), b"unchanged").unwrap();
            }
            let link = root.path().join("link");
            junction(&link, &target);
            Self { root, target, link }
        }
    }

    /// A junction `link` to `target`; making one needs no administrator rights.
    fn junction(link: &Path, target: &Path) {
        let created = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(created.success());
    }

    impl Drop for Fixture {
        // Removes the junction itself, never what it points to.
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.link);
        }
    }

    /// Lists `folder` for `id` and returns the entry named `name`.
    async fn listed(broker: &Broker, id: &Identity, folder: &Path, name: &str) -> Entry {
        let reply = broker
            .start(id.clone(), folder.to_string_lossy().into())
            .await
            .unwrap();
        assert!(reply.batch.complete);
        reply
            .batch
            .entries
            .into_iter()
            .find(|entry| entry.name == name)
            .unwrap()
    }

    #[tokio::test]
    async fn junction_folder_activates_as_a_folder_at_its_own_path() {
        let fixture = Fixture::new();
        let broker = broker();
        let id = identity(0, 1);
        let entry = listed(&broker, &id, fixture.root.path(), "link").await;
        // The list still shows it as a link.
        assert_eq!(entry.kind, EntryKind::Link);
        let reply = broker
            .activate(id.clone(), entry.id, LaunchVerb::Default, None)
            .await
            .unwrap();
        assert_eq!(reply.kind, ActivationKind::Folder);
        assert_eq!(reply.path.as_deref(), fixture.link.to_str());
        assert_ne!(reply.path.as_deref(), fixture.target.to_str());
        broker.cancel(&id).await.unwrap();
    }

    #[tokio::test]
    async fn listing_inside_a_junction_shows_the_target_entries() {
        let fixture = Fixture::new();
        let broker = broker();
        let id = identity(0, 1);
        let entry = listed(&broker, &id, fixture.root.path(), "link").await;
        let path = broker
            .activate(id.clone(), entry.id, LaunchVerb::Default, None)
            .await
            .unwrap()
            .path
            .unwrap();
        let inside = identity(0, 2);
        let reply = broker.start(inside.clone(), path).await.unwrap();
        assert!(reply.batch.complete);
        let mut names: Vec<_> = reply.batch.entries.into_iter().map(|e| e.name).collect();
        names.sort();
        assert_eq!(names, ["first.txt", "한글 second.txt"]);
        broker.cancel(&inside).await.unwrap();
        assert_eq!(fs::read_dir(&fixture.target).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn broken_junction_reports_not_found() {
        let fixture = Fixture::new();
        let broker = broker();
        let id = identity(0, 1);
        let entry = listed(&broker, &id, fixture.root.path(), "link").await;
        fs::remove_dir_all(&fixture.target).unwrap();
        assert_eq!(
            broker
                .activate(id.clone(), entry.id, LaunchVerb::Default, None)
                .await
                .unwrap_err()
                .code,
            FaultCode::NotFound
        );
        // The broken junction itself is still there.
        assert!(fs::symlink_metadata(&fixture.link).is_ok());
        broker.cancel(&id).await.unwrap();
    }

    #[tokio::test]
    async fn a_junction_that_cannot_be_followed_keeps_the_listing() {
        let fixture = Fixture::new();
        // A junction to itself: Windows reports a link loop when following it.
        let looped = fixture.root.path().join("loop");
        junction(&looped, &looped);
        let broker = broker();
        let id = identity(0, 1);
        let entries = broker
            .start(id.clone(), fixture.root.path().to_string_lossy().into())
            .await
            .unwrap()
            .batch
            .entries;
        let named = |name: &str| entries.iter().find(|e| e.name == name).unwrap().clone();
        let (entry, target) = (named("loop"), named("target"));
        assert_eq!(entry.kind, EntryKind::Link);
        assert_eq!(
            broker
                .activate(id.clone(), entry.id, LaunchVerb::Default, None)
                .await
                .unwrap_err()
                .code,
            FaultCode::InvalidPath
        );
        // The pane's listing and its worker are still there.
        assert!(
            broker
                .locate(id.clone(), target.id)
                .await
                .unwrap()
                .index
                .is_some()
        );
        assert_eq!(
            broker.read(id.clone(), Some(0)).await.unwrap().batch.total,
            3
        );
        broker.cancel(&id).await.unwrap();
        fs::remove_dir(&looped).unwrap();
    }
}
