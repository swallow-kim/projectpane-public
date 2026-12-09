//! The dropped-streams path of `apply_entry` on plain NTFS, in the default test
//! run. `prepare_entry` sets `drop_streams` only for a destination volume
//! without `FILE_NAMED_STREAMS` (WSL, FAT32, exFAT); the ignored WSL tests
//! reach it that way. Here the decision is forced on a prepared entry, so a
//! regression on the drop path is caught without such a volume.
use super::super::stream_copy::stream_inventory;
use super::*;

const STREAMS: [(&str, &[u8]); 2] = [
    ("Zone.Identifier", b"[ZoneTransfer]\r\nZoneId=3\r\n"),
    ("custom", b"custom stream"),
];

/// The named streams a file lists, by its path.
fn stream_count(path: &str) -> usize {
    let identity = capture_source(path).unwrap();
    let primary = File::open(path).unwrap();
    stream_inventory(&identity, &primary).unwrap().len()
}

/// With `drop_streams` the file is copied without its streams: the outcome is
/// `Changed`, the target holds the primary bytes and lists no stream, and the
/// source keeps both streams. Without it (the control) the target keeps both.
#[test]
fn dropped_streams_copy_only_the_primary_bytes() {
    for drop in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let source_dir = root.path().join("source");
        let target_dir = root.path().join("target");
        fs::create_dir(&source_dir).unwrap();
        fs::create_dir(&target_dir).unwrap();
        let path = source_dir.join("download.bin");
        let bytes = b"primary bytes ".repeat(1024);
        fs::write(&path, &bytes).unwrap();
        for (name, value) in STREAMS {
            fs::write(format!("{}:{name}", path.display()), value).unwrap();
        }
        let source = capture_source(path.to_str().unwrap()).unwrap();
        let destination = capture_source(target_dir.to_str().unwrap()).unwrap();
        let parent = Arc::new(TargetFolder {
            handle: guarded_io::open(&destination, false).unwrap(),
            path: destination.path.clone(),
        });
        let input = guarded_io::open(&source, false).unwrap();
        let plan = EnginePlan {
            workers: 1,
            source: None,
            destination: None,
        };
        let mut prepared =
            match prepare_entry(&source, input, &parent, "download.bin", false, &plan) {
                Ok(Entry::Copy(prepared)) => prepared,
                Ok(Entry::Skip(skipped)) => panic!("skipped {skipped:?}"),
                Err(error) => panic!("prepare failed: {error:?}"),
            };
        // NTFS stores named streams, so the real decision keeps them, and
        // without volume profiles the byte loop copies the file.
        assert!(!prepared.drop_streams);
        assert!(!prepared.uses_copyfile2());
        prepared.drop_streams = drop;

        let applied = apply_entry(
            prepared,
            &AtomicBool::new(false),
            &mut vec![0; 1024 * 1024],
            &|_| {},
        );

        assert!(applied.error.is_none(), "drop={drop}: {:?}", applied.error);
        assert_eq!(
            (applied.outcome.status, applied.outcome.hresult),
            (ItemStatus::Changed, 0),
            "drop={drop}"
        );
        let target = target_dir.join("download.bin");
        let target_text = target.to_str().unwrap();
        assert_eq!(
            applied.outcome.destination.as_deref(),
            Path::new(&destination.path).join("download.bin").to_str()
        );
        assert_eq!(fs::read(&target).unwrap(), bytes, "drop={drop}");
        if drop {
            assert_eq!(stream_count(target_text), 0);
            for (name, _) in STREAMS {
                assert_eq!(
                    fs::read(format!("{target_text}:{name}"))
                        .unwrap_err()
                        .kind(),
                    std::io::ErrorKind::NotFound,
                    "{name}"
                );
            }
        } else {
            assert_eq!(stream_count(target_text), STREAMS.len());
            for (name, value) in STREAMS {
                assert_eq!(fs::read(format!("{target_text}:{name}")).unwrap(), value);
            }
        }
        assert_eq!(fs::read(&path).unwrap(), bytes, "drop={drop}");
        assert_eq!(stream_count(path.to_str().unwrap()), STREAMS.len());
        for (name, value) in STREAMS {
            assert_eq!(
                fs::read(format!("{}:{name}", path.display())).unwrap(),
                value,
                "drop={drop}: {name}"
            );
        }
    }
}
