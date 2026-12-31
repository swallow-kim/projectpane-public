use super::*;
use std::{
    path::Path,
    process::{Command, Stdio},
};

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

/// A listing of `root` and the entry id of `name` in it.
fn listed(root: &Path, name: &str) -> (Listing, String) {
    let mut listing = Listing::default();
    let batch = listing
        .handle(Request::Open {
            path: root.to_str().unwrap().into(),
            view: ListingView::default(),
            track_changes: false,
        })
        .unwrap();
    assert!(batch.complete);
    let id = batch
        .entries
        .into_iter()
        .find(|entry| entry.name == name)
        .unwrap()
        .id;
    (listing, id)
}

#[test]
fn only_opening_follows_a_junction() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    let link = root.path().join("link");
    junction(&link, &target);
    let (mut listing, id) = listed(root.path(), "link");
    // Every other caller resolves a link as before.
    assert_eq!(
        listing.activation_target(&id).unwrap_err().code,
        FaultCode::InvalidPath
    );
    assert_eq!(
        listing
            .activation_targets(std::slice::from_ref(&id))
            .unwrap_err()
            .code,
        FaultCode::InvalidPath
    );
    let opened = listing.open_target(&id).unwrap();
    assert_eq!(opened.kind, ActivationKind::Folder);
    assert_eq!(opened.path, link.to_str().unwrap());
    // The same through the worker's request: only `followLinks` follows.
    for (follow_links, expected) in [(false, Err(FaultCode::InvalidPath)), (true, Ok(()))] {
        let request = Request::Activate {
            entry_id: id.clone(),
            follow_links,
        };
        match listing.respond(request) {
            Ok(WorkerResponse::Target(target)) => {
                assert_eq!(expected, Ok(()));
                assert_eq!(target.path, link.to_str().unwrap());
            }
            Ok(_) => panic!("not a target"),
            Err(fault) => assert_eq!(expected, Err(fault.code)),
        }
    }
    fs::remove_dir(&link).unwrap();
}

#[test]
fn an_activate_request_without_follow_links_does_not_follow() {
    let request: Request =
        serde_json::from_value(serde_json::json!({"kind": "activate", "entryId": "entry"}))
            .unwrap();
    assert!(matches!(
        request,
        Request::Activate {
            follow_links: false,
            ..
        }
    ));
}

#[test]
fn a_link_that_cannot_be_followed_is_invalid_path() {
    // `invalid_path` keeps the read worker; `io_error` would end the listing.
    let root = tempfile::tempdir().unwrap();
    let looped = root.path().join("loop");
    junction(&looped, &looped);
    let (listing, id) = listed(root.path(), "loop");
    assert_eq!(
        listing.open_target(&id).unwrap_err().code,
        FaultCode::InvalidPath
    );
    fs::remove_dir(&looped).unwrap();
}

#[test]
fn a_link_replaced_by_a_plain_folder_is_not_opened() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    let link = root.path().join("link");
    junction(&link, &target);
    let (listing, id) = listed(root.path(), "link");
    fs::remove_dir(&link).unwrap();
    fs::create_dir(&link).unwrap();
    assert_eq!(
        listing.open_target(&id).unwrap_err().code,
        FaultCode::InvalidPath
    );
}

#[test]
fn unknown_entries_still_cannot_be_opened() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("odd"), b"unchanged").unwrap();
    let mut listing = Listing {
        root: Some(root.path().into()),
        ..Listing::default()
    };
    listing
        .retain(StoredEntry {
            remote: None,
            name: OsStr::new("odd").into(),
            kind: EntryKind::Unknown,
            modified_at_ms: 0,
            size_bytes: 0,
        })
        .unwrap();
    let id = native_id::encode(OsStr::new("odd"));
    assert_eq!(
        listing.open_target(&id).unwrap_err().code,
        FaultCode::InvalidPath
    );
}

#[test]
fn a_file_link_opens_at_its_own_path() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target.txt");
    fs::write(&target, b"unchanged").unwrap();
    let link = root.path().join("link.txt");
    // Symbolic links need administrator rights or Developer Mode.
    if let Err(error) = std::os::windows::fs::symlink_file(&target, &link) {
        eprintln!("skipped: cannot create a symbolic link here ({error})");
        return;
    }
    let (listing, id) = listed(root.path(), "link.txt");
    assert_eq!(
        listing.activation_target(&id).unwrap_err().code,
        FaultCode::InvalidPath
    );
    let opened = listing.open_target(&id).unwrap();
    assert_eq!(opened.kind, ActivationKind::File);
    assert_eq!(opened.path, link.to_str().unwrap());
    fs::remove_file(&target).unwrap();
    assert_eq!(
        listing.open_target(&id).unwrap_err().code,
        FaultCode::NotFound
    );
    fs::remove_file(&link).unwrap();
}
