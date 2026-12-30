use super::{NativeFileOperationLane, budget::kept_destinations, capture_source, check_plan};
use crate::domain::{EntryKind, FaultCode, MAX_FRAME, operations::*};
use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

fn source(path: &Path) -> OperationSource {
    capture_source(path.to_str().unwrap()).unwrap()
}

#[tokio::test]
#[cfg_attr(miri, ignore = "requires real Windows Shell COM")]
async fn many_files_with_long_paths_all_move_and_the_record_stays_readable() {
    // Given: a move whose source and destination paths together do not fit into one record.
    let fixture = tempfile::tempdir().unwrap();
    let room = 200 - fixture.path().to_str().unwrap().len();
    let (from, to) = (
        fixture.path().join(format!("a{}", "f".repeat(room - 60))),
        fixture.path().join(format!("b{}", "t".repeat(room - 60))),
    );
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    let names: Vec<_> = (0..600)
        .map(|index| format!("{}{index:04}.txt", "n".repeat(70)))
        .collect();
    let sources: Vec<_> = names
        .iter()
        .map(|name| {
            let path = from.join(name);
            fs::write(&path, name).unwrap();
            source(&path)
        })
        .collect();
    let paths: usize = sources
        .iter()
        .map(|source| source.path.len() + to.to_str().unwrap().len() + 75)
        .sum();
    assert!(paths > MAX_FRAME, "the fixture must not fit: {paths}");
    let plan = OperationPlan {
        project_id: None,
        action: PreparedAction::Move {
            sources,
            destination: source(&to),
        },
    };
    check_plan(&plan).unwrap();
    // When: it runs.
    let lane = NativeFileOperationLane::start().unwrap();
    let report = lane
        .execute(plan, 0, Arc::new(AtomicBool::new(false)))
        .await
        .unwrap();
    lane.shutdown().await.unwrap();
    // Then: nothing stays behind and every item is accounted for.
    assert_eq!(fs::read_dir(&from).unwrap().count(), 0);
    for name in &names {
        assert_eq!(fs::read_to_string(to.join(name)).unwrap(), *name);
    }
    assert_eq!(report.status(), OperationStatus::Succeeded);
    assert_eq!(report.counts.changed, 600);
    assert_eq!(report.items.len(), 600);
    // The first item tells the folder that all of them went to.
    let first = &report.items[0];
    let name = Path::new(&first.source).file_name().unwrap();
    assert_eq!(first.destination.as_deref(), to.join(name).to_str());
    assert!(
        report.items[1..]
            .iter()
            .all(|item| item.destination.is_none())
    );
    let completion = OperationCompletion {
        schema_version: 1,
        id: "fixture-1".into(),
        report,
    };
    completion.validate().unwrap();
}

fn listed(count: usize, folder: &str) -> Vec<OperationSource> {
    (0..count)
        .map(|index| OperationSource {
            path: format!("C:\\{folder}\\{index:04}.txt"),
            kind: EntryKind::File,
            volume: 1,
            file_index: index as u64,
        })
        .collect()
}

#[test]
fn a_destination_is_dropped_only_when_the_record_cannot_hold_them_all() {
    let to = listed(1, &"t".repeat(100)).remove(0);
    // Both paths of every item fit: nothing is left out.
    assert_eq!(kept_destinations(&listed(100, "from"), &to), Ok(usize::MAX));
    // Only the sources fit: one destination names the folder for all.
    assert_eq!(
        kept_destinations(&listed(1000, &"f".repeat(100)), &to),
        Ok(1)
    );
    // Not even the sources fit: refuse before anything is moved.
    assert_eq!(
        kept_destinations(&listed(1000, &"f".repeat(240)), &to)
            .unwrap_err()
            .code,
        FaultCode::PayloadLimit
    );
}
