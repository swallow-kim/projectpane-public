use super::super::capture_source;
use super::*;
fn source(path: &Path) -> OperationSource {
    capture_source(path.to_str().unwrap()).unwrap()
}
fn run(
    roots: Vec<OperationSource>,
    destination: OperationSource,
    name: &str,
    extract: bool,
) -> OperationReport {
    let PreparedAction::Archive {
        roots,
        descendants,
        destination,
        name,
        extract,
    } = prepare(roots, destination, name.into(), extract).unwrap()
    else {
        panic!()
    };
    execute(
        &roots,
        &descendants,
        &destination,
        &name,
        extract,
        &AtomicBool::new(false),
        &Default::default(),
    )
    .unwrap()
}
#[test]
fn windows_zip_roundtrip_multiple_unicode_files_hidden_file_empty_folder_and_zone() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("한글 공백");
    fs::create_dir_all(folder.join("empty")).unwrap();
    fs::write(folder.join("a.txt"), b"original bytes").unwrap();
    fs::write(root.join(".env"), b"hidden-like bytes").unwrap();
    let report = run(
        vec![source(&folder), source(&root.join(".env"))],
        source(root),
        "result.zip",
        false,
    );
    assert_eq!(report.status(), OperationStatus::Succeeded, "{report:?}");
    fs::write(
        format!("{}:Zone.Identifier", root.join("result.zip").display()),
        b"[ZoneTransfer]\r\nZoneId=3\r\n",
    )
    .unwrap();
    let report = run(
        vec![source(&root.join("result.zip"))],
        source(root),
        "extracted",
        true,
    );
    assert_eq!(report.status(), OperationStatus::Succeeded, "{report:?}");
    assert_eq!(
        fs::read(root.join("extracted/한글 공백/a.txt")).unwrap(),
        b"original bytes"
    );
    assert_eq!(
        fs::read(root.join("extracted/.env")).unwrap(),
        b"hidden-like bytes"
    );
    assert!(root.join("extracted/한글 공백/empty").is_dir());
    assert_eq!(
        fs::read(format!(
            "{}:Zone.Identifier",
            root.join("extracted/한글 공백/a.txt").display()
        ))
        .unwrap(),
        b"[ZoneTransfer]\r\nZoneId=3\r\n"
    );
    assert_eq!(fs::read(folder.join("a.txt")).unwrap(), b"original bytes");
    assert!(
        prepare(
            vec![source(&folder)],
            source(root),
            "result.zip".into(),
            false
        )
        .is_err()
    );
}
#[test]
fn corrupt_archive_is_not_reported_as_success_and_does_not_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("a.txt"), b"verify CRC bytes").unwrap();
    assert_eq!(
        run(
            vec![source(&root.join("a.txt"))],
            source(root),
            "data.zip",
            false
        )
        .status(),
        OperationStatus::Succeeded
    );
    let mut bytes = fs::read(root.join("data.zip")).unwrap();
    let central = bytes.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
    bytes[central + 16] ^= 0xff;
    fs::write(root.join("data.zip"), bytes).unwrap();
    let report = run(
        vec![source(&root.join("data.zip"))],
        source(root),
        "partial",
        true,
    );
    assert!(!report.evidence.perform_succeeded);
    assert_eq!(report.counts.unknown, 1);
    assert_eq!(fs::read(root.join("a.txt")).unwrap(), b"verify CRC bytes");
    assert!(
        prepare(
            vec![source(&root.join("data.zip"))],
            source(root),
            "partial".into(),
            true
        )
        .is_err()
    );
}
#[test]
fn cancellation_before_archive_creation_and_output_inside_source_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("folder");
    fs::create_dir(&folder).unwrap();
    assert!(
        prepare(
            vec![source(&folder)],
            source(&folder),
            "inside.zip".into(),
            false
        )
        .is_err()
    );
    fs::write(root.join("a.txt"), b"unchanged").unwrap();
    assert_eq!(
        execute(
            &[source(&root.join("a.txt"))],
            &[],
            &source(root),
            "cancel.zip",
            false,
            &AtomicBool::new(true),
            &Default::default()
        )
        .unwrap_err()
        .code,
        FaultCode::Cancelled
    );
    assert!(!root.join("cancel.zip").exists());
}

/// Deletes the WSL fixture folder when the test ends, pass or fail.
struct RemoveOnDrop(std::path::PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        match fs::remove_dir_all(&self.0) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("could not remove {}: {error}", self.0.display())
            }
            _ => {}
        }
    }
}

#[test]
#[ignore = "needs PROJECTPANE_WSL_FIXTURE_PARENT"]
fn wsl_destination_gets_archives_without_zone_side_files() {
    let parent = std::env::var("PROJECTPANE_WSL_FIXTURE_PARENT")
        .expect("set PROJECTPANE_WSL_FIXTURE_PARENT to a folder under \\\\wsl.localhost");
    // A fresh child: creating it fails if the name is taken.
    let child = Path::new(&parent).join(format!(
        "projectpane-archive-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&child).unwrap();
    let guard = RemoveOnDrop(child);
    // The test proves nothing on a folder that can store streams.
    let folder = super::super::guarded_io::open(&source(&guard.0), false).unwrap();
    assert!(
        !super::super::stream_copy::has_named_streams(&folder).unwrap(),
        "the fixture folder stores named streams; point the variable at a WSL folder"
    );
    drop(folder);
    let zone = b"[ZoneTransfer]\r\nZoneId=3\r\n";

    // A marked download on NTFS: a zip with a folder, and a loose marked file.
    let local = tempfile::tempdir().unwrap();
    let root = local.path();
    fs::create_dir_all(root.join("pack/inner")).unwrap();
    fs::write(root.join("pack/a.txt"), b"alpha").unwrap();
    fs::write(root.join("pack/inner/b.txt"), b"bravo").unwrap();
    let made = run(
        vec![source(&root.join("pack"))],
        source(root),
        "pack.zip",
        false,
    );
    assert_eq!(made.status(), OperationStatus::Succeeded, "{made:?}");
    let zip = root.join("pack.zip");
    fs::write(format!("{}:Zone.Identifier", zip.display()), zone).unwrap();
    fs::write(root.join("loose.txt"), b"loose").unwrap();
    fs::write(
        format!("{}:Zone.Identifier", root.join("loose.txt").display()),
        zone,
    )
    .unwrap();

    // Extracting the marked zip into WSL writes the files without the mark.
    let extracted = run(vec![source(&zip)], source(&guard.0), "extracted", true);
    assert_eq!(
        extracted.status(),
        OperationStatus::Succeeded,
        "{extracted:?}"
    );
    assert_eq!(
        fs::read(guard.0.join("extracted/pack/a.txt")).unwrap(),
        b"alpha"
    );
    assert_eq!(
        fs::read(guard.0.join("extracted/pack/inner/b.txt")).unwrap(),
        b"bravo"
    );

    // Compressing a marked file into WSL writes the zip without the mark.
    let compressed = run(
        vec![source(&root.join("loose.txt"))],
        source(&guard.0),
        "loose.zip",
        false,
    );
    assert_eq!(
        compressed.status(),
        OperationStatus::Succeeded,
        "{compressed:?}"
    );
    assert!(guard.0.join("loose.zip").is_file());

    // The destination holds the archive results and nothing else: no mark
    // became a side file, whether named with `:` or with the U+F03A that
    // stands in for it on a 9P share.
    let mut names = Vec::new();
    let mut folders = vec![guard.0.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            assert!(
                !name.contains(':') && !name.contains('\u{F03A}'),
                "side file {name:?} in {}",
                folder.display()
            );
            let path = entry.path();
            names.push(
                path.strip_prefix(&guard.0)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
            if entry.file_type().unwrap().is_dir() {
                folders.push(path);
            }
        }
    }
    names.sort();
    assert_eq!(
        names,
        [
            "extracted",
            "extracted/pack",
            "extracted/pack/a.txt",
            "extracted/pack/inner",
            "extracted/pack/inner/b.txt",
            "loose.zip",
        ]
    );

    // The sources on NTFS keep their marks.
    assert_eq!(
        fs::read(format!("{}:Zone.Identifier", zip.display())).unwrap(),
        zone
    );
    assert_eq!(
        fs::read(format!(
            "{}:Zone.Identifier",
            root.join("loose.txt").display()
        ))
        .unwrap(),
        zone
    );
}

#[test]
fn compressing_a_marked_file_on_ntfs_marks_the_zip() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let zone = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    fs::write(root.join("download.txt"), b"downloaded").unwrap();
    let marked = format!("{}:Zone.Identifier", root.join("download.txt").display());
    fs::write(&marked, zone).unwrap();
    let report = run(
        vec![source(&root.join("download.txt"))],
        source(root),
        "download.zip",
        false,
    );
    assert_eq!(report.status(), OperationStatus::Succeeded, "{report:?}");
    let zip_mark = format!("{}:Zone.Identifier", root.join("download.zip").display());
    assert_eq!(fs::read(zip_mark).unwrap(), zone);
    assert_eq!(fs::read(marked).unwrap(), zone);
}
