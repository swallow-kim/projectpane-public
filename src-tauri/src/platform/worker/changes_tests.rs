use super::*;
use crate::platform::worker::ALLOCATION_OVERHEAD;
use crate::platform::worker::entry::UNKNOWN_MODIFIED_AT_MS;
use std::collections::BTreeMap;

impl Listing {
    fn revision(&self) -> u64 {
        self.revision.max(1)
    }
}

fn file(name: &str, size: u64) -> StoredEntry {
    StoredEntry {
        remote: None,
        name: OsStr::new(name).into(),
        kind: EntryKind::File,
        modified_at_ms: 1_700_000_000_000,
        size_bytes: size,
    }
}

fn build(entries: Vec<StoredEntry>, view: ListingView) -> Listing {
    let mut listing = Listing {
        view,
        revision: 1,
        ..Listing::default()
    };
    for entry in entries {
        assert!(listing.retain(entry).unwrap());
    }
    listing.rebuild_view();
    listing
}

fn listing(names: &[(&str, u64)], view: ListingView) -> Listing {
    build(names.iter().map(|(n, s)| file(n, *s)).collect(), view)
}

fn pending(names: &[&str]) -> PendingChanges {
    let mut pending = PendingChanges::default();
    for name in names {
        pending.record(OsStr::new(name));
    }
    pending
}

fn present(rows: &[(&str, u64)]) -> impl FnMut(&OsStr) -> Recheck + use<> {
    let rows: Vec<(String, u64)> = rows.iter().map(|(n, s)| (n.to_string(), *s)).collect();
    move |name: &OsStr| {
        rows.iter()
            .find(|(n, _)| OsStr::new(n) == name)
            .map_or(Recheck::Absent, |(n, s)| Recheck::Present(file(n, *s)))
    }
}

fn absent() -> impl FnMut(&OsStr) -> Recheck {
    |_: &OsStr| Recheck::Absent
}

fn visible_names(listing: &Listing) -> Vec<String> {
    listing
        .visible
        .iter()
        .map(|i| listing.entries[*i].name.to_string_lossy().into_owned())
        .collect()
}

fn name_asc() -> ListingView {
    ListingView {
        sort: SortColumn::Name,
        direction: SortDirection::Asc,
        folders_first: false,
        filter: String::new(),
    }
}

fn size_asc() -> ListingView {
    ListingView {
        sort: SortColumn::Size,
        ..name_asc()
    }
}

fn filtered(filter: &str) -> ListingView {
    ListingView {
        filter: filter.into(),
        ..name_asc()
    }
}

fn assert_consistent(listing: &Listing) {
    let view = &listing.view;
    for pair in listing.visible.windows(2) {
        assert!(pair[0] < listing.entries.len() && pair[1] < listing.entries.len());
        assert_eq!(
            compare(&listing.entries[pair[0]], &listing.entries[pair[1]], view),
            std::cmp::Ordering::Less
        );
    }
    let expected: usize = listing
        .entries
        .iter()
        .map(|e| e.name.len() + ALLOCATION_OVERHEAD)
        .sum();
    assert_eq!(listing.name_bytes, expected);
}

#[test]
fn an_added_name_is_inserted_in_sort_order() {
    let mut l = listing(&[("a.txt", 1), ("c.txt", 1)], name_asc());
    let before = l.revision();
    let out = l.apply_changes(pending(&["b.txt"]), true, &mut present(&[("b.txt", 1)]));
    assert_eq!(
        out,
        SyncOutcome {
            revision: before + 1,
            total: 3,
            applied: 1,
            full_reason: None
        }
    );
    assert_eq!(visible_names(&l), ["a.txt", "b.txt", "c.txt"]);
    assert_consistent(&l);
}

#[test]
fn a_removed_name_leaves_the_view_and_the_snapshot_shrinks() {
    let mut l = listing(&[("a.txt", 1), ("b.txt", 1)], name_asc());
    let before = l.snapshot_bytes();
    let out = l.apply_changes(pending(&["a.txt"]), true, &mut absent());
    assert_eq!((out.total, out.applied, out.full_reason), (1, 1, None));
    assert_eq!(visible_names(&l), ["b.txt"]);
    assert!(l.snapshot_bytes() < before);
    assert_consistent(&l);
}

#[test]
fn a_rename_is_old_absent_and_new_present() {
    let mut l = listing(&[("a.txt", 1), ("b.txt", 1)], name_asc());
    let before = l.revision();
    let out = l.apply_changes(
        pending(&["a.txt", "z.txt"]),
        true,
        &mut present(&[("z.txt", 1)]),
    );
    assert_eq!(
        out,
        SyncOutcome {
            revision: before + 1,
            total: 2,
            applied: 2,
            full_reason: None
        }
    );
    assert_eq!(visible_names(&l), ["b.txt", "z.txt"]);
    assert_consistent(&l);
}

#[test]
fn duplicate_and_reordered_names_give_the_same_listing() {
    let rows = [("a", 1), ("b", 2), ("c", 3), ("d", 4)];
    let after = [("b", 9), ("e", 1), ("f", 5)];
    let mut first = listing(&rows, name_asc());
    let mut second = listing(&rows, name_asc());
    let before = first.revision();
    let p1 = pending(&["a", "b", "e", "f", "a", "b"]);
    let p2 = pending(&["f", "f", "e", "b", "a"]);
    assert_eq!(p1.len(), 4);
    assert_eq!(p2.len(), 4);
    first.apply_changes(p1, true, &mut present(&after));
    second.apply_changes(p2, true, &mut present(&after));
    assert_eq!(visible_names(&first), visible_names(&second));
    assert_eq!(visible_names(&first), ["b", "c", "d", "e", "f"]);
    assert_eq!(first.revision(), before + 1);
    assert_eq!(second.revision(), before + 1);
    // The same changes again find nothing new: no revision bump.
    let again = first.apply_changes(pending(&["e", "a", "b", "f"]), true, &mut present(&after));
    assert_eq!((again.applied, again.revision), (0, before + 1));
    assert_eq!(visible_names(&first), ["b", "c", "d", "e", "f"]);
    assert_consistent(&first);
}

#[test]
fn rename_out_of_the_filter_hides_the_row() {
    let mut l = listing(&[("b.txt", 1)], filtered("b"));
    assert_eq!(visible_names(&l), ["b.txt"]);
    let out = l.apply_changes(
        pending(&["b.txt", "z.txt"]),
        true,
        &mut present(&[("z.txt", 1)]),
    );
    assert_eq!(visible_names(&l), Vec::<String>::new());
    assert_eq!((out.total, out.full_reason), (0, None));
    assert_eq!(l.entries.len(), 1);
    assert_consistent(&l);
}

#[test]
fn rename_into_the_filter_shows_the_row() {
    let mut l = listing(&[("a.txt", 1)], filtered("b"));
    assert!(visible_names(&l).is_empty());
    let out = l.apply_changes(
        pending(&["a.txt", "b2.txt"]),
        true,
        &mut present(&[("b2.txt", 1)]),
    );
    assert_eq!(visible_names(&l), ["b2.txt"]);
    assert_eq!((out.total, out.full_reason), (1, None));
    assert_consistent(&l);
}

#[test]
fn a_size_change_moves_the_row_when_sorted_by_size() {
    let mut l = listing(&[("a", 1), ("b", 2), ("c", 3)], size_asc());
    l.apply_changes(pending(&["a"]), true, &mut present(&[("a", 10)]));
    assert_eq!(visible_names(&l), ["b", "c", "a"]);
    assert_consistent(&l);
}

#[test]
fn removing_many_keeps_every_visible_index_valid() {
    let names: Vec<String> = (0..1_000).map(|i| format!("f{i:04}")).collect();
    let rows: Vec<(&str, u64)> = names.iter().map(|n| (n.as_str(), 1)).collect();
    let mut l = listing(&rows, name_asc());
    let even: Vec<&str> = names.iter().step_by(2).map(String::as_str).collect();
    let out = l.apply_changes(pending(&even), true, &mut absent());
    assert_eq!((out.applied, out.total), (500, 500));
    assert_eq!(l.visible.len(), 500);
    assert_eq!(l.entries.len(), 500);
    assert!(l.visible.iter().all(|i| *i < l.entries.len()));
    let expected: Vec<String> = names.iter().skip(1).step_by(2).cloned().collect();
    assert_eq!(visible_names(&l), expected);
    assert_consistent(&l);
}

#[test]
fn overflow_discards_names_and_requires_full() {
    let mut l = listing(&[("a", 1)], name_asc());
    let before = l.revision();
    let mut p = pending(&["b"]);
    p.mark_overflow();
    assert_eq!(p.len(), 0);
    assert!(!p.is_empty());
    let out = l.apply_changes(p, true, &mut present(&[("b", 1)]));
    assert_eq!(
        (out.applied, out.full_reason, out.revision),
        (0, Some(FullReason::Overflow), before)
    );
    assert_eq!(visible_names(&l), ["a"]);
}

#[test]
fn pending_over_4096_names_requires_full() {
    let mut p = PendingChanges::default();
    for i in 0..4_097 {
        p.record(OsStr::new(&format!("f{i:05}")));
    }
    assert_eq!(p.len(), 0);
    assert!(!p.is_empty());
    // Later names are ignored once the limit is reached.
    p.record(OsStr::new("late"));
    assert_eq!(p.len(), 0);
    let out = listing(&[], name_asc()).apply_changes(p, true, &mut absent());
    assert_eq!(out.full_reason, Some(FullReason::PendingLimit));
}

#[test]
fn exactly_4096_names_stay_pending() {
    let mut p = PendingChanges::default();
    for i in 0..4_096 {
        p.record(OsStr::new(&format!("f{i:05}")));
    }
    assert_eq!(p.len(), 4_096);
    let out = listing(&[], name_asc()).apply_changes(p, true, &mut absent());
    assert_eq!(out.full_reason, Some(FullReason::TooMany));
}

#[test]
fn pending_over_1_mib_requires_full() {
    let mut p = PendingChanges::default();
    // 250 Hangul syllables (3 bytes each) and 5 digits: 755 bytes a name,
    // 1,400 names = 1,057,000 bytes, past 1,048,576.
    let stem = "가".repeat(250);
    for i in 0..1_400 {
        let name = format!("{stem}{i:05}");
        assert_eq!(name.chars().count(), 255);
        p.record(OsStr::new(&name));
    }
    assert_eq!(p.len(), 0);
    assert!(!p.is_empty());
    let out = listing(&[], name_asc()).apply_changes(p, true, &mut absent());
    assert_eq!(out.full_reason, Some(FullReason::PendingLimit));
}

#[test]
fn a_failed_recheck_applies_nothing() {
    let mut l = listing(&[("a", 1), ("b", 1)], name_asc());
    let before = l.revision();
    let mut recheck = |name: &OsStr| {
        if name == "b" {
            Recheck::Failed
        } else {
            Recheck::Absent
        }
    };
    let out = l.apply_changes(pending(&["a", "b"]), true, &mut recheck);
    assert_eq!(
        (out.applied, out.full_reason, out.revision, out.total),
        (0, Some(FullReason::TrackerFailed), before, 2)
    );
    assert_eq!(visible_names(&l), ["a", "b"]);
}

#[test]
fn more_than_1500_changes_require_full() {
    let mut p = PendingChanges::default();
    for i in 0..1_501 {
        p.record(OsStr::new(&format!("f{i:05}")));
    }
    let mut called = false;
    let out = listing(&[], name_asc()).apply_changes(p, true, &mut |_: &OsStr| {
        called = true;
        Recheck::Absent
    });
    assert_eq!(out.full_reason, Some(FullReason::TooMany));
    assert!(!called, "too many changes are refused before any recheck");
}

#[test]
fn exactly_1500_changes_are_applied() {
    let names: Vec<String> = (0..1_500).map(|i| format!("f{i:05}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut l = listing(&[], name_asc());
    let out = l.apply_changes(pending(&refs), true, &mut |name: &OsStr| {
        Recheck::Present(file(&name.to_string_lossy(), 1))
    });
    assert_eq!(
        (out.applied, out.total, out.full_reason),
        (1_500, 1_500, None)
    );
    assert_eq!(visible_names(&l), names);
    assert_consistent(&l);
}

#[test]
fn capped_listing_requires_full() {
    let mut l = listing(&[("a", 1)], name_asc());
    l.cap_reason = Some("entry_limit");
    let before = l.revision();
    let out = l.apply_changes(pending(&["b"]), true, &mut present(&[("b", 1)]));
    assert_eq!(
        (out.applied, out.full_reason, out.revision),
        (0, Some(FullReason::Capped), before)
    );
    assert_eq!(visible_names(&l), ["a"]);
}

#[test]
fn root_change_applies_nothing() {
    let mut l = listing(&[("a", 1), ("b", 1)], name_asc());
    let before = l.revision();
    let mut called = false;
    let out = l.apply_changes(pending(&["a", "b"]), false, &mut |_: &OsStr| {
        called = true;
        Recheck::Absent
    });
    assert_eq!(
        (out.applied, out.full_reason, out.revision, out.total),
        (0, Some(FullReason::RootChanged), before, 2)
    );
    assert!(!called);
    assert_eq!(visible_names(&l), ["a", "b"]);
}

#[test]
fn root_change_wins_over_overflow() {
    let mut l = listing(&[("a", 1)], name_asc());
    let mut p = PendingChanges::default();
    p.mark_overflow();
    let out = l.apply_changes(p, false, &mut absent());
    assert_eq!(out.full_reason, Some(FullReason::RootChanged));
}

#[test]
fn a_short_name_alias_requires_full() {
    let mut l = listing(&[("a.txt", 1)], name_asc());
    let before = l.revision();
    let out = l.apply_changes(
        pending(&["LONGNA~1.TXT"]),
        true,
        &mut present(&[("LONGNA~1.TXT", 1)]),
    );
    assert_eq!(
        (out.applied, out.full_reason, out.revision),
        (0, Some(FullReason::ShortName), before)
    );
    assert_eq!(visible_names(&l), ["a.txt"]);
}

#[test]
fn a_long_new_name_with_a_tilde_is_applied() {
    let mut l = listing(&[("a.txt", 1)], name_asc());
    let out = l.apply_changes(
        pending(&["notes~backup.txt"]),
        true,
        &mut present(&[("notes~backup.txt", 1)]),
    );
    assert_eq!((out.applied, out.full_reason), (1, None));
    assert_eq!(visible_names(&l), ["a.txt", "notes~backup.txt"]);
}

#[test]
fn a_known_name_with_a_tilde_is_applied() {
    let mut l = listing(&[("a~1.txt", 1), ("b.txt", 1)], size_asc());
    let out = l.apply_changes(pending(&["a~1.txt"]), true, &mut present(&[("a~1.txt", 5)]));
    assert_eq!((out.applied, out.full_reason), (1, None));
    assert_eq!(visible_names(&l), ["b.txt", "a~1.txt"]);
    let out = l.apply_changes(pending(&["a~1.txt"]), true, &mut absent());
    assert_eq!((out.applied, out.full_reason), (1, None));
    assert_eq!(visible_names(&l), ["b.txt"]);
}

#[test]
fn adding_past_max_entries_requires_full() {
    let names: Vec<String> = (0..MAX_ENTRIES).map(|i| format!("{i:06}")).collect();
    let mut l = build(names.iter().map(|n| file(n, 1)).collect(), name_asc());
    assert_eq!(l.entries.len(), MAX_ENTRIES);
    let before = l.revision();
    let out = l.apply_changes(pending(&["new"]), true, &mut present(&[("new", 1)]));
    assert_eq!(
        (out.applied, out.full_reason, out.revision, out.total),
        (0, Some(FullReason::Capped), before, MAX_ENTRIES)
    );
    assert_eq!(l.visible.len(), MAX_ENTRIES);
    // Removing one and adding one in the same sync stays within the limit.
    let out = l.apply_changes(
        pending(&["000000", "new"]),
        true,
        &mut present(&[("new", 1)]),
    );
    assert_eq!((out.applied, out.full_reason), (2, None));
    assert_eq!(l.entries.len(), MAX_ENTRIES);
    assert_eq!(
        l.visible.last().map(|i| &*l.entries[*i].name),
        Some(OsStr::new("new"))
    );
}

#[test]
fn a_change_whose_entry_exceeds_the_wire_budget_requires_full() {
    let mut l = listing(&[("a", 1)], name_asc());
    let long = "x".repeat(MAX_ENTRY_ID);
    let out = l.apply_changes(pending(&[&long]), true, &mut present(&[(&long, 1)]));
    assert_eq!(out.full_reason, Some(FullReason::Capped));
    assert_eq!(visible_names(&l), ["a"]);
}

fn notification(next: u32, action: u32, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut record = Vec::new();
    record.extend_from_slice(&next.to_le_bytes());
    record.extend_from_slice(&action.to_le_bytes());
    record.extend_from_slice(&u32::try_from(units.len() * 2).unwrap().to_le_bytes());
    for unit in units {
        record.extend_from_slice(&unit.to_le_bytes());
    }
    record
}

fn chain(records: &[(u32, &str)]) -> Vec<u8> {
    let mut buffer = Vec::new();
    for (index, (action, name)) in records.iter().enumerate() {
        let mut record = notification(0, *action, name);
        while !record.len().is_multiple_of(4) {
            record.push(0);
        }
        if index + 1 < records.len() {
            let next = u32::try_from(record.len()).unwrap();
            record[..4].copy_from_slice(&next.to_le_bytes());
        }
        buffer.extend_from_slice(&record);
    }
    buffer
}

fn pending_names(pending: &PendingChanges) -> Vec<String> {
    let mut names: Vec<String> = pending
        .names
        .iter()
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn notifications_parse_names_and_both_rename_halves() {
    // FILE_ACTION_ADDED = 1, RENAMED_OLD_NAME = 4, RENAMED_NEW_NAME = 5.
    let buffer = chain(&[(1, "a"), (4, "b"), (5, "c"), (3, "한글.txt")]);
    let mut p = PendingChanges::default();
    parse_notifications(&buffer, &mut p);
    assert!(!p.overflow && !p.limit);
    assert_eq!(pending_names(&p), ["a", "b", "c", "한글.txt"]);
    assert_eq!(p.bytes, 3 + "한글.txt".len());
}

#[test]
fn zero_byte_completion_marks_overflow() {
    let mut p = PendingChanges::default();
    parse_notifications(&[], &mut p);
    assert!(!p.is_empty());
    assert!(p.overflow);
}

#[test]
fn a_truncated_record_marks_overflow() {
    let mut buffer = chain(&[(1, "a"), (1, "b")]);
    // Point the first record's next offset past the buffer end.
    buffer[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut p = PendingChanges::default();
    parse_notifications(&buffer, &mut p);
    assert!(p.overflow);
    assert_eq!(p.len(), 0);

    // Records of 16 and 12 + 6 bytes: every cut before the second name ends.
    let whole = chain(&[(1, "a"), (1, "bcd")]);
    for cut in 1..34 {
        let mut p = PendingChanges::default();
        parse_notifications(&whole[..cut], &mut p);
        assert!(p.overflow, "cut at {cut}");
    }
    let mut p = PendingChanges::default();
    parse_notifications(&whole[..34], &mut p);
    assert_eq!(
        (p.overflow, pending_names(&p)),
        (false, vec!["a".into(), "bcd".into()])
    );

    // A name length running past the end, an odd length and a path separator.
    for bad in [
        {
            let mut r = notification(0, 1, "a");
            r[8..12].copy_from_slice(&100_u32.to_le_bytes());
            r
        },
        {
            let mut r = notification(0, 1, "ab");
            r[8..12].copy_from_slice(&3_u32.to_le_bytes());
            r
        },
        notification(0, 1, ""),
        notification(0, 1, "sub\\x"),
        notification(0, 1, "sub/x"),
    ] {
        let mut p = PendingChanges::default();
        parse_notifications(&bad, &mut p);
        assert!(p.overflow);
    }
}

#[test]
fn overflow_and_limit_ignore_later_names() {
    let mut p = pending(&["a"]);
    p.mark_overflow();
    p.record(OsStr::new("b"));
    assert_eq!(p.len(), 0);
    assert!(p.overflow);
    let empty = PendingChanges::default();
    assert!(empty.is_empty());
    assert!(!pending(&["a"]).is_empty());
}

#[test]
fn from_metadata_matches_the_directory_entry() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("file.txt"), b"hello").unwrap();
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    for item in std::fs::read_dir(dir.path()).unwrap() {
        let item = item.unwrap();
        let listed = StoredEntry::from_dir_entry(&item);
        let metadata = std::fs::symlink_metadata(item.path()).unwrap();
        let rechecked = StoredEntry::from_metadata(&item.file_name(), &metadata);
        assert_eq!(listed.name, rechecked.name);
        assert_eq!(listed.kind, rechecked.kind);
        assert_eq!(listed.size_bytes, rechecked.size_bytes);
        assert_eq!(listed.modified_at_ms, rechecked.modified_at_ms);
    }
}

// --- Property check: incremental application equals a fresh build. ---

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[derive(Clone, Copy)]
struct Row {
    kind: EntryKind,
    size: u64,
    modified: i64,
}

const POOL: &[&str] = &[
    "a",
    "A2",
    "a10",
    "b.txt",
    "B.TXT.bak",
    "c.rs",
    "file1",
    "file01",
    "file2",
    "file10",
    "zeta",
    "Ünïcode",
    "é1",
    "É2",
    "한글",
    "한글2.txt",
    "readme.md",
    "Makefile",
    ".hidden",
    "data_1.csv",
    "data_10.csv",
    "photo.JPG",
    "photo.jpg2",
    "noext",
    "Z",
    "1",
    "01",
    "001x",
    "ab1cd",
    "AB1CD2",
    "mixed.Tar.GZ",
];

fn row_entry(name: &str, row: Row) -> StoredEntry {
    StoredEntry {
        remote: None,
        name: OsStr::new(name).into(),
        kind: row.kind,
        modified_at_ms: row.modified,
        size_bytes: row.size,
    }
}

fn random_row(rng: &mut Lcg) -> Row {
    let kind = match rng.below(5) {
        0 => EntryKind::Folder,
        1 => EntryKind::Link,
        _ => EntryKind::File,
    };
    let size = if kind == EntryKind::File && rng.below(6) != 0 {
        rng.below(8)
    } else {
        u64::MAX
    };
    let modified = if rng.below(6) == 0 {
        UNKNOWN_MODIFIED_AT_MS
    } else {
        i64::try_from(rng.below(5)).unwrap()
    };
    Row {
        kind,
        size,
        modified,
    }
}

fn fresh(state: &BTreeMap<&'static str, Row>, view: &ListingView) -> Listing {
    build(
        state.iter().map(|(n, r)| row_entry(n, *r)).collect(),
        view.clone(),
    )
}

#[test]
fn applying_changes_matches_a_fresh_listing() {
    let views = [
        name_asc(),
        ListingView {
            direction: SortDirection::Desc,
            ..name_asc()
        },
        size_asc(),
        ListingView {
            sort: SortColumn::Size,
            direction: SortDirection::Desc,
            folders_first: true,
            filter: String::new(),
        },
        ListingView {
            sort: SortColumn::Modified,
            ..name_asc()
        },
        ListingView {
            sort: SortColumn::Type,
            folders_first: true,
            ..name_asc()
        },
        filtered("a"),
        filtered("1"),
        ListingView {
            sort: SortColumn::Size,
            filter: "é".into(),
            ..name_asc()
        },
        ListingView {
            direction: SortDirection::Desc,
            filter: "TXT".into(),
            ..name_asc()
        },
    ];
    let mut rng = Lcg(0x5eed_1234_abcd_0042);
    for round in 0..300 {
        let view = &views[round % views.len()];
        let mut state: BTreeMap<&'static str, Row> = BTreeMap::new();
        for name in POOL {
            if rng.below(2) == 0 {
                state.insert(name, random_row(&mut rng));
            }
        }
        let mut listing = fresh(&state, view);
        for step in 0..4 {
            let mut touched: Vec<&'static str> = Vec::new();
            for _ in 0..rng.below(9) {
                let name = POOL[usize::try_from(rng.below(POOL.len() as u64)).unwrap()];
                match rng.below(4) {
                    // add or replace
                    0 => {
                        state.insert(name, random_row(&mut rng));
                        touched.push(name);
                    }
                    // remove
                    1 => {
                        state.remove(name);
                        touched.push(name);
                    }
                    // rename to another pool name
                    2 => {
                        let to = POOL[usize::try_from(rng.below(POOL.len() as u64)).unwrap()];
                        if let Some(row) = state.remove(name) {
                            state.insert(to, row);
                        }
                        touched.push(name);
                        touched.push(to);
                    }
                    // size or time change in place
                    _ => {
                        if let Some(row) = state.get_mut(name) {
                            if row.kind == EntryKind::File {
                                row.size = rng.below(8);
                            }
                            row.modified = i64::try_from(rng.below(5)).unwrap();
                        }
                        touched.push(name);
                    }
                }
            }
            // Some notifications name a file whose final state is unchanged.
            if rng.below(3) == 0 {
                touched.push(POOL[usize::try_from(rng.below(POOL.len() as u64)).unwrap()]);
            }
            let before_names = visible_names(&listing);
            let before_revision = listing.revision();
            let mut pending = PendingChanges::default();
            for name in &touched {
                pending.record(OsStr::new(name));
            }
            let snapshot = state.clone();
            let out = listing.apply_changes(pending, true, &mut |name: &OsStr| {
                let name = name.to_str().unwrap();
                snapshot
                    .get_key_value(name)
                    .map_or(Recheck::Absent, |(n, r)| Recheck::Present(row_entry(n, *r)))
            });
            let expected = fresh(&state, view);
            let context = format!("round {round} step {step} view {view:?} touched {touched:?}");
            assert_eq!(out.full_reason, None, "{context}");
            assert_eq!(
                visible_names(&listing),
                visible_names(&expected),
                "{context}"
            );
            assert_eq!(out.total, expected.visible.len(), "{context}");
            assert_eq!(listing.name_bytes, expected.name_bytes, "{context}");
            assert_eq!(listing.entries.len(), expected.entries.len(), "{context}");
            assert_consistent(&listing);
            if out.applied == 0 {
                assert_eq!(out.revision, before_revision, "{context}");
                assert_eq!(visible_names(&listing), before_names, "{context}");
            } else {
                assert_eq!(out.revision, before_revision + 1, "{context}");
            }
        }
    }
}

#[test]
fn pending_names_up_to_exactly_1_mib_are_kept() {
    // 1,024 names of 1,024 bytes fill the budget exactly.
    let names: Vec<String> = (0..1_024)
        .map(|i| format!("{i:04}{}", "x".repeat(1_020)))
        .collect();
    let mut p = PendingChanges::default();
    for name in &names {
        p.record(OsStr::new(name));
    }
    assert_eq!(p.bytes, MAX_PENDING_NAME_BYTES);
    assert_eq!(p.len(), 1_024);
    assert!(!p.limit);
    p.record(OsStr::new("y"));
    assert_eq!(p.len(), 0);
    assert_eq!(p.bytes, 0);
    assert!(p.limit);
}

#[test]
fn a_stream_change_records_the_file_name() {
    let buffer = chain(&[
        (3, "setup.exe:Zone.Identifier"),
        (3, "data.bin:Zone.Identifier:$DATA"),
    ]);
    let mut p = PendingChanges::default();
    parse_notifications(&buffer, &mut p);
    assert!(!p.overflow);
    assert_eq!(pending_names(&p), ["data.bin", "setup.exe"]);

    let buffer = chain(&[(3, "setup.exe:Zone.Identifier:$DATA")]);
    let mut p = PendingChanges::default();
    parse_notifications(&buffer, &mut p);
    assert_eq!(pending_names(&p), ["setup.exe"]);
}

#[test]
fn a_stream_without_a_file_name_records_nothing() {
    let buffer = chain(&[(3, ":x"), (1, "a")]);
    let mut p = PendingChanges::default();
    parse_notifications(&buffer, &mut p);
    assert!(!p.overflow);
    assert_eq!(pending_names(&p), ["a"]);
    let mut p = PendingChanges::default();
    parse_notifications(&chain(&[(3, ":x")]), &mut p);
    assert!(!p.overflow);
    assert!(p.is_empty());
}

#[test]
fn dot_entries_are_skipped() {
    let buffer = chain(&[(1, "."), (2, ".."), (1, "..."), (1, ".hidden")]);
    let mut p = PendingChanges::default();
    parse_notifications(&buffer, &mut p);
    assert!(!p.overflow);
    assert_eq!(pending_names(&p), ["...", ".hidden"]);
}

// --- Sync in the read worker: when names are taken and what answers. ---

use crate::platform::project_roots::is_local_root;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// Stands in for the change tracker; counts how often each part is asked.
#[derive(Clone, Default)]
struct FakeSource {
    names: Arc<Mutex<Vec<&'static str>>>,
    takes: Arc<AtomicUsize>,
    failed: Arc<AtomicBool>,
    moved: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
    /// Answers for the next `root_matches` calls, before `moved` decides.
    root_answers: Arc<Mutex<std::collections::VecDeque<bool>>>,
    /// `take` marks the source failed, as a read error while gathering would.
    fail_on_take: Arc<AtomicBool>,
}

impl FakeSource {
    fn with(names: &[&'static str]) -> Self {
        let fake = Self::default();
        fake.names.lock().unwrap().extend_from_slice(names);
        fake
    }
}

impl ChangeSource for FakeSource {
    fn take(&self) -> PendingChanges {
        self.takes.fetch_add(1, Ordering::SeqCst);
        if self.fail_on_take.load(Ordering::SeqCst) {
            self.failed.store(true, Ordering::SeqCst);
        }
        pending(&std::mem::take(&mut *self.names.lock().unwrap()))
    }
    fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }
    fn root_matches(&self, _root: &std::path::Path) -> bool {
        self.root_answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(!self.moved.load(Ordering::SeqCst))
    }
}

/// Only the last clone dropped is the one the listing held.
struct Held(FakeSource);
impl ChangeSource for Held {
    fn take(&self) -> PendingChanges {
        self.0.take()
    }
    fn failed(&self) -> bool {
        self.0.failed()
    }
    fn root_matches(&self, root: &std::path::Path) -> bool {
        self.0.root_matches(root)
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        self.0.dropped.store(true, Ordering::SeqCst);
    }
}

fn open(listing: &mut Listing, root: &std::path::Path, track_changes: bool) -> Batch {
    listing
        .handle(Request::Open {
            path: root.to_str().unwrap().into(),
            view: name_asc(),
            track_changes,
        })
        .unwrap()
}

fn finish(listing: &mut Listing) {
    while listing.iterator.is_some() {
        listing.handle(Request::Advance).unwrap();
    }
}

fn synced(listing: &mut Listing) -> SyncOutcome {
    match listing.respond(Request::Sync).unwrap() {
        WorkerResponse::Synced(outcome) => outcome,
        other => panic!("unexpected response {other:?}"),
    }
}

#[test]
fn sync_without_tracking_requires_full() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    finish(&mut l);
    assert!(l.tracker.is_none());
    let before = l.revision();
    let outcome = synced(&mut l);
    assert_eq!(outcome.full_reason, Some(FullReason::NotTracked));
    assert_eq!(
        (outcome.applied, outcome.total, outcome.revision),
        (0, 1, before)
    );
    assert_eq!(l.sync().unwrap().full_reason, Some(FullReason::NotTracked));
}

#[test]
fn sync_before_any_open_requires_full() {
    let mut l = Listing::default();
    assert_eq!(synced(&mut l).full_reason, Some(FullReason::NotTracked));
}

#[test]
fn network_roots_are_never_tracked() {
    assert!(!is_local_root(r"\\server\share\x"));
    assert!(!is_local_root(r"\\wsl.localhost\Ubuntu"));
    assert!(!is_local_root(r"\\wsl$\Ubuntu\home"));
    assert!(!is_local_root(r"\\?\UNC\server\share"));
    assert!(!is_local_root("relative"));
    assert!(!is_local_root(""));
}

#[cfg(windows)]
#[test]
fn the_temp_folder_is_a_local_root() {
    let dir = tempfile::tempdir().unwrap();
    assert!(is_local_root(dir.path().to_str().unwrap()));
}

#[test]
fn sync_while_loading_keeps_names_for_later() {
    let dir = tempfile::tempdir().unwrap();
    for index in 0..=BATCH_SIZE {
        std::fs::write(dir.path().join(format!("f{index:04}.txt")), b"").unwrap();
    }
    let mut l = Listing::default();
    let first = open(&mut l, dir.path(), false);
    assert!(!first.complete);
    let fake = FakeSource::with(&["b"]);
    l.tracker = Some(Box::new(fake.clone()));
    let outcome = synced(&mut l);
    assert_eq!(outcome.applied, 0);
    assert_eq!(outcome.full_reason, None);
    assert_eq!(outcome.revision, first.revision);
    assert_eq!(outcome.total, first.total);
    assert_eq!(fake.takes.load(Ordering::SeqCst), 0);
    assert_eq!(fake.names.lock().unwrap().len(), 1);
    finish(&mut l);
    // After the enumeration ends the name is taken and checked again; `b`
    // does not exist, so nothing changes.
    let outcome = synced(&mut l);
    assert_eq!(fake.takes.load(Ordering::SeqCst), 1);
    assert_eq!((outcome.applied, outcome.full_reason), (0, None));
    assert_eq!(outcome.total, BATCH_SIZE + 1);
}

#[test]
fn sync_applies_a_rechecked_name_from_the_source() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    finish(&mut l);
    let fake = FakeSource::with(&["b.txt", "a.txt"]);
    l.tracker = Some(Box::new(fake.clone()));
    std::fs::write(dir.path().join("b.txt"), b"yy").unwrap();
    std::fs::remove_file(dir.path().join("a.txt")).unwrap();
    let before = l.revision();
    let outcome = synced(&mut l);
    assert_eq!((outcome.applied, outcome.full_reason), (2, None));
    assert_eq!((outcome.revision, outcome.total), (before + 1, 1));
    assert_eq!(visible_names(&l), ["b.txt"]);
    assert_eq!(l.entries[l.visible[0]].size_bytes, 2);
    // Nothing more recorded: nothing changes and the revision stays.
    let outcome = synced(&mut l);
    assert_eq!((outcome.applied, outcome.revision), (0, before + 1));
}

#[test]
fn a_failed_source_requires_full_and_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    let fake = FakeSource::with(&["a.txt"]);
    fake.failed.store(true, Ordering::SeqCst);
    l.tracker = Some(Box::new(Held(fake.clone())));
    assert_eq!(synced(&mut l).full_reason, Some(FullReason::TrackerFailed));
    assert!(fake.dropped.load(Ordering::SeqCst));
    assert!(l.tracker.is_none());
    assert_eq!(fake.takes.load(Ordering::SeqCst), 0);
    assert_eq!(synced(&mut l).full_reason, Some(FullReason::NotTracked));
}

#[test]
fn a_failed_source_is_dropped_by_the_next_request_of_any_kind() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    finish(&mut l);
    let fake = FakeSource::with(&["a.txt"]);
    l.tracker = Some(Box::new(Held(fake.clone())));
    // A healthy tracker stays through other requests.
    l.respond(Request::Window {
        offset: 0,
        limit: 1,
    })
    .unwrap();
    assert!(!fake.dropped.load(Ordering::SeqCst));
    fake.failed.store(true, Ordering::SeqCst);
    l.respond(Request::Window {
        offset: 0,
        limit: 1,
    })
    .unwrap();
    assert!(fake.dropped.load(Ordering::SeqCst));
    assert!(l.tracker.is_none());
    assert_eq!(fake.takes.load(Ordering::SeqCst), 0);
    // The sync that follows reads in full without asking the source.
    assert_eq!(synced(&mut l).full_reason, Some(FullReason::NotTracked));
}

#[test]
fn a_moved_root_applies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    let fake = FakeSource::with(&["a.txt", "b.txt"]);
    fake.moved.store(true, Ordering::SeqCst);
    l.tracker = Some(Box::new(fake.clone()));
    std::fs::remove_file(dir.path().join("a.txt")).unwrap();
    let before = l.revision();
    let outcome = synced(&mut l);
    assert_eq!(outcome.full_reason, Some(FullReason::RootChanged));
    assert_eq!((outcome.applied, outcome.revision), (0, before));
    assert_eq!(visible_names(&l), ["a.txt"]);
}

#[test]
fn a_new_open_drops_the_previous_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    let fake = FakeSource::default();
    l.tracker = Some(Box::new(Held(fake.clone())));
    open(&mut l, dir.path(), false);
    assert!(fake.dropped.load(Ordering::SeqCst));
    assert!(l.tracker.is_none());
}

#[test]
fn a_failed_open_keeps_no_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    let fake = FakeSource::default();
    l.tracker = Some(Box::new(Held(fake.clone())));
    let missing = dir.path().join("missing");
    assert!(
        l.handle(Request::Open {
            path: missing.to_str().unwrap().into(),
            view: name_asc(),
            track_changes: true,
        })
        .is_err()
    );
    assert!(fake.dropped.load(Ordering::SeqCst));
    assert!(l.tracker.is_none());
}

#[cfg(windows)]
#[test]
fn a_recheck_builds_the_row_the_enumeration_builds() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("file.txt"), b"hello").unwrap();
    std::fs::write(dir.path().join("empty"), b"").unwrap();
    std::fs::write(dir.path().join("한글 이름.txt"), vec![7u8; 70_000]).unwrap();
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    /// Clears the read-only flag even when an assertion fails, so the
    /// temporary folder can be removed.
    struct Writable(std::path::PathBuf);
    impl Drop for Writable {
        fn drop(&mut self) {
            if let Ok(metadata) = std::fs::metadata(&self.0) {
                let mut permissions = metadata.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                let _ = std::fs::set_permissions(&self.0, permissions);
            }
        }
    }
    let readonly = dir.path().join("readonly.txt");
    std::fs::write(&readonly, b"r").unwrap();
    let _writable = Writable(readonly.clone());
    let mut permissions = std::fs::metadata(&readonly).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&readonly, permissions).unwrap();
    let root = dir.path().to_path_buf().into_boxed_path();
    let mut checked = 0;
    for item in std::fs::read_dir(dir.path()).unwrap() {
        let item = item.unwrap();
        let listed = StoredEntry::from_dir_entry(&item);
        let Recheck::Present(rechecked) = super::recheck_name(&root, &item.file_name()) else {
            panic!("{:?} was not found", item.file_name());
        };
        assert_eq!(listed.name, rechecked.name);
        assert_eq!(listed.kind, rechecked.kind);
        assert_eq!(listed.size_bytes, rechecked.size_bytes);
        assert_eq!(listed.modified_at_ms, rechecked.modified_at_ms);
        checked += 1;
    }
    assert_eq!(checked, 5);
}

#[cfg(windows)]
#[test]
fn a_recheck_answers_present_only_for_the_exact_spelling() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("A.txt"), b"x").unwrap();
    std::fs::write(dir.path().join("trail"), b"x").unwrap();
    let root = dir.path().to_path_buf().into_boxed_path();
    assert!(matches!(
        super::recheck_name(&root, OsStr::new("A.txt")),
        Recheck::Present(entry) if &*entry.name == OsStr::new("A.txt")
    ));
    for other in ["a.txt", "A.TXT", "missing.txt", "trail.", "trail "] {
        assert!(
            matches!(
                super::recheck_name(&root, OsStr::new(other)),
                Recheck::Absent
            ),
            "{other}"
        );
    }
    // A wildcard is never a file name; it must not match another entry.
    for wildcard in ["*", "A.tx?", "A<", "A\"txt"] {
        assert!(
            matches!(
                super::recheck_name(&root, OsStr::new(wildcard)),
                Recheck::Failed
            ),
            "{wildcard}"
        );
    }
}

#[test]
fn a_root_moved_while_rechecking_applies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    let fake = FakeSource::with(&["a.txt", "b.txt"]);
    // Matches before the rechecks, no longer after them.
    fake.root_answers.lock().unwrap().extend([true, false]);
    l.tracker = Some(Box::new(fake.clone()));
    std::fs::remove_file(dir.path().join("a.txt")).unwrap();
    std::fs::write(dir.path().join("b.txt"), b"x").unwrap();
    let before = l.revision();
    let outcome = synced(&mut l);
    assert_eq!(outcome.full_reason, Some(FullReason::RootChanged));
    assert_eq!((outcome.applied, outcome.revision), (0, before));
    assert_eq!(visible_names(&l), ["a.txt"]);
    assert!(fake.root_answers.lock().unwrap().is_empty());
    assert!(l.tracker.is_some());
}

#[test]
fn a_source_failing_while_taking_applies_nothing_and_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    std::fs::write(dir.path().join("b.txt"), b"x").unwrap();
    let fake = FakeSource::with(&["b.txt"]);
    fake.fail_on_take.store(true, Ordering::SeqCst);
    l.tracker = Some(Box::new(Held(fake.clone())));
    let before = l.revision();
    let outcome = synced(&mut l);
    assert_eq!(outcome.full_reason, Some(FullReason::TrackerFailed));
    assert_eq!((outcome.applied, outcome.revision), (0, before));
    assert_eq!(fake.takes.load(Ordering::SeqCst), 1);
    assert!(fake.dropped.load(Ordering::SeqCst));
    assert!(l.tracker.is_none());
    assert!(visible_names(&l).is_empty());
}

#[cfg(windows)]
#[test]
fn a_failed_recheck_drops_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Listing::default();
    open(&mut l, dir.path(), false);
    std::fs::write(dir.path().join("b.txt"), b"x").unwrap();
    // A wildcard cannot be checked exactly, so its recheck fails.
    let fake = FakeSource::with(&["b.txt", "x*"]);
    l.tracker = Some(Box::new(Held(fake.clone())));
    let before = l.revision();
    let outcome = synced(&mut l);
    assert_eq!(outcome.full_reason, Some(FullReason::TrackerFailed));
    assert_eq!((outcome.applied, outcome.revision), (0, before));
    assert!(visible_names(&l).is_empty());
    assert!(fake.dropped.load(Ordering::SeqCst));
    assert_eq!(synced(&mut l).full_reason, Some(FullReason::NotTracked));
}

#[cfg(windows)]
#[test]
#[ignore = "creates names Win32 paths cannot reach"]
fn a_recheck_tells_apart_names_that_differ_by_a_trailing_dot() {
    let dir = tempfile::tempdir().unwrap();
    let verbatim =
        |name: &str| std::path::PathBuf::from(format!(r"\\?\{}\{name}", dir.path().display()));
    std::fs::write(verbatim("same"), b"1").unwrap();
    std::fs::write(verbatim("same."), b"22").unwrap();
    let root = dir.path().to_path_buf().into_boxed_path();
    for (name, size) in [("same", 1), ("same.", 2)] {
        let Recheck::Present(entry) = super::recheck_name(&root, OsStr::new(name)) else {
            panic!("{name} was not found");
        };
        assert_eq!((&*entry.name, entry.size_bytes), (OsStr::new(name), size));
    }
    std::fs::remove_file(verbatim("same.")).unwrap();
    assert!(matches!(
        super::recheck_name(&root, OsStr::new("same.")),
        Recheck::Absent
    ));
}
