//! Copies that get a new name because their own is taken in the destination.
use super::tests::{all_outcomes, fixture, leaf, sealed_capture, wait};
use super::*;
use std::collections::BTreeSet;
const OWN_FOLDER: NewNames = NewNames {
    scope: NewNameScope::OwnFolder,
    language: NameLanguage::Ko,
};
const ALL: NewNames = NewNames {
    scope: NewNameScope::All,
    language: NameLanguage::Ko,
};
fn request(jobs: &CopyJobs, roots: &[&Path], target: &Path) -> BeginJob {
    let paths: Vec<_> = roots
        .iter()
        .map(|root| root.to_str().unwrap().to_owned())
        .collect();
    BeginJob {
        capture_id: sealed_capture(jobs, &paths).id,
        destination: target.to_str().unwrap().into(),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
    }
}
/// Copies `roots` into `target` and returns the names the copies were given.
fn copied(
    jobs: &Arc<CopyJobs>,
    roots: &[&Path],
    target: &Path,
    names: NewNames,
) -> (Snapshot, Vec<String>) {
    let (started, names) = jobs
        .begin_new_names(request(jobs, roots, target), names)
        .unwrap();
    let done = wait(jobs, &started.id);
    assert_eq!(done.status, CopyStatus::Succeeded, "{:?}", done.failure);
    (done, names)
}
fn listed(folder: &Path) -> BTreeSet<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}
fn names(expected: &[&str]) -> BTreeSet<String> {
    expected.iter().map(|name| (*name).to_owned()).collect()
}
#[test]
fn a_file_pasted_into_its_own_folder_becomes_a_numbered_copy() {
    let (_temp, jobs, source, _) = fixture();
    let report = source.join("보고서.txt");
    fs::write(&report, b"report").unwrap();
    for name in [
        "보고서 - 복사본.txt",
        "보고서 - 복사본 (2).txt",
        "보고서 - 복사본 (3).txt",
    ] {
        let (_, given) = copied(&jobs, &[&report], &source, OWN_FOLDER);
        assert_eq!(given, [name]);
        assert_eq!(fs::read(source.join(name)).unwrap(), b"report");
    }
    assert_eq!(fs::read(&report).unwrap(), b"report");
    assert_eq!(listed(&source).len(), 4);
}
#[test]
fn a_folder_pasted_into_its_own_folder_is_copied_whole() {
    let (_temp, jobs, source, _) = fixture();
    let folder = source.join("folder.v1");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::write(folder.join("sub").join("inner.txt"), b"inner").unwrap();
    let (_, given) = copied(&jobs, &[&folder], &source, OWN_FOLDER);
    assert_eq!(given, ["folder.v1 - 복사본"]);
    assert_eq!(
        fs::read(
            source
                .join("folder.v1 - 복사본")
                .join("sub")
                .join("inner.txt")
        )
        .unwrap(),
        b"inner"
    );
}
/// More roots than are in flight at once, so every copy must get the name
/// chosen for its own source and not a neighbour's.
#[test]
fn many_files_each_get_the_name_chosen_for_them() {
    let (_temp, jobs, source, _) = fixture();
    let files: Vec<_> = (0..700)
        .map(|n| source.join(format!("item-{n}.txt")))
        .collect();
    for (n, path) in files.iter().enumerate() {
        fs::write(path, n.to_string()).unwrap();
    }
    fs::write(source.join("item-5 - 복사본.txt"), b"older copy").unwrap();
    let roots: Vec<_> = files.iter().map(PathBuf::as_path).collect();
    let (done, given) = copied(&jobs, &roots, &source, OWN_FOLDER);
    assert_eq!(done.roots_completed, 700);
    assert_eq!(given[4], "item-4 - 복사본.txt");
    assert_eq!(given[5], "item-5 - 복사본 (2).txt");
    for (n, name) in given.iter().enumerate() {
        assert_eq!(
            fs::read_to_string(source.join(name)).unwrap(),
            n.to_string()
        );
    }
    assert_eq!(
        fs::read(source.join("item-5 - 복사본.txt")).unwrap(),
        b"older copy"
    );
}
#[test]
fn another_item_with_the_name_is_still_a_conflict() {
    let (_temp, jobs, source, target) = fixture();
    let own = target.join("own.txt");
    let other = source.join("other.txt");
    fs::write(&own, b"own").unwrap();
    fs::write(&other, b"new").unwrap();
    fs::write(target.join("other.txt"), b"kept").unwrap();
    let error = jobs
        .begin_new_names(request(&jobs, &[&own, &other], &target), OWN_FOLDER)
        .unwrap_err();
    assert_eq!(error.code, FaultCode::DestinationExists);
    assert_eq!(listed(&target), names(&["own.txt", "other.txt"]));
    assert!(jobs.list().unwrap().is_empty());
}
#[test]
fn new_names_for_all_keeps_the_names_that_are_free() {
    let (temp, jobs, source, target) = fixture();
    let second = temp.path().join("second");
    fs::create_dir(&second).unwrap();
    let taken = source.join("taken.txt");
    let copy = source.join("taken - 복사본.txt");
    let twin = source.join("twin.txt");
    let other_twin = second.join("TWIN.txt");
    for path in [&taken, &copy, &twin, &other_twin] {
        fs::write(path, path.to_str().unwrap()).unwrap();
    }
    fs::write(target.join("taken.txt"), b"kept").unwrap();
    let (_, given) = copied(&jobs, &[&taken, &copy, &twin, &other_twin], &target, ALL);
    // The free name of a later source is not given to an earlier copy.
    assert_eq!(
        given,
        [
            "taken - 복사본 (2).txt",
            "taken - 복사본.txt",
            "twin.txt",
            "TWIN - 복사본.txt"
        ]
    );
    for (name, path) in given.iter().zip([&taken, &copy, &twin, &other_twin]) {
        assert_eq!(
            fs::read_to_string(target.join(name)).unwrap(),
            path.to_str().unwrap()
        );
    }
    assert_eq!(fs::read(target.join("taken.txt")).unwrap(), b"kept");
}
#[test]
fn a_name_taken_after_it_was_chosen_is_never_overwritten() {
    fn take(jobs: &CopyJobs, id: &str) {
        let header: Header = read_one(&jobs.directory.join(format!("{id}.header"))).unwrap();
        let folder = PathBuf::from(header.destination.unwrap().path);
        fs::write(folder.join("a - 복사본.txt"), b"someone else's").unwrap();
    }
    let (_temp, jobs, source, _) = fixture();
    let file = source.join("a.txt");
    fs::write(&file, b"a").unwrap();
    *jobs.before_copy.lock().unwrap() = Some(take);
    let (started, _) = jobs
        .begin_new_names(request(&jobs, &[&file], &source), OWN_FOLDER)
        .unwrap();
    let done = wait(&jobs, &started.id);
    assert_eq!(done.status, CopyStatus::Failed);
    assert_eq!(
        fs::read(source.join("a - 복사본.txt")).unwrap(),
        b"someone else's"
    );
    assert_eq!(listed(&source).len(), 2);
}
/// 2.0.x refuses a record with a field or a value it does not know.
#[test]
fn the_record_of_a_renamed_copy_is_the_one_older_versions_read() {
    let (temp, jobs, source, _) = fixture();
    let file = source.join("a.txt");
    let tree = source.join("tree");
    fs::write(&file, b"a").unwrap();
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("b.txt"), b"b").unwrap();
    let (done, _) = copied(&jobs, &[&file, &tree], &source, OWN_FOLDER);
    let header = fs::read_to_string(jobs.directory.join(format!("{}.header", done.id))).unwrap();
    assert!(
        header.contains(r#""conflictPolicy":"fail","name":null"#),
        "{header}"
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let replayed = reopened.snapshot(&done.id).unwrap();
    assert_eq!(replayed.status, CopyStatus::Succeeded);
    assert_eq!(replayed.counts.changed, done.counts.changed);
    let outcomes = all_outcomes(&reopened, &done.id, OutcomeFilter::All);
    let made: BTreeSet<_> = outcomes
        .iter()
        .map(|item| leaf(item.destination.as_deref().unwrap()).to_owned())
        .collect();
    assert_eq!(made, names(&["a - 복사본.txt", "tree - 복사본", "b.txt"]));
}
#[test]
fn new_names_go_with_neither_one_name_nor_skipping() {
    let (_temp, jobs, source, _) = fixture();
    let file = source.join("a.txt");
    fs::write(&file, b"a").unwrap();
    let named = BeginJob {
        name: Some("b.txt".into()),
        ..request(&jobs, &[&file], &source)
    };
    let skipping = BeginJob {
        conflict_policy: ConflictPolicy::Skip,
        ..request(&jobs, &[&file], &source)
    };
    for request in [named, skipping] {
        let error = jobs.begin_new_names(request, OWN_FOLDER).unwrap_err();
        assert_eq!(error.code, FaultCode::InvalidRequest);
    }
    assert_eq!(listed(&source).len(), 1);
}
/// The window selects the copies by these names; it takes answers below 256 KiB.
#[test]
fn a_started_copy_tells_its_names_unless_they_are_too_many() {
    let (_temp, jobs, source, _) = fixture();
    let file = source.join("a.txt");
    fs::write(&file, b"a").unwrap();
    let (job, given) = copied(&jobs, &[&file], &source, OWN_FOLDER);
    let plain = serde_json::to_value(&job).unwrap();
    let mut named = serde_json::to_value(StartedCopy::new(job.clone(), given)).unwrap();
    assert_eq!(
        named.as_object_mut().unwrap().remove("copyNames"),
        Some(serde_json::json!(["a - 복사본.txt"]))
    );
    assert_eq!(named, plain);
    let unnamed = StartedCopy::new(job.clone(), Vec::new());
    assert_eq!(serde_json::to_value(unnamed).unwrap(), plain);
    let many = |count: usize, name: String| StartedCopy::new(job.clone(), vec![name; count]);
    assert_eq!(many(1000, "a".into()).copy_names.len(), 1000);
    assert!(many(1001, "a".into()).copy_names.is_empty());
    assert!(many(1000, "가".repeat(255)).copy_names.is_empty());
}
