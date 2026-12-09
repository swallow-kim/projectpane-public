# ProjectPane 1.10.0 validation

This release adds an opt-in setting, "Apply folder changes item by item (experimental, local drives only)", off by default. When it is on and a pane shows a local folder, the read worker records the folder's changes on its own thread. Each sync re-checks the changed names against the folder and the webview applies them to the list item by item instead of reading the whole folder again. A pane that syncs checks at most every 1 second; a pane whose last sync fell back to a full read keeps the usual 3 seconds until a sync applies again. With the setting off, behavior is the same as 1.9.0.

Product commit of the checks below: the commit that precedes the release preparation commit on the `incremental-watch` branch (`c13639e`). Nothing here was measured on the desktop; the figures below are automated checks only, and none of the desktop checks listed under "Not done" was done. No installer was built, signed or published for this record.

## Limits and measurements

Measured with a release build on a folder of 96,000 files, median of 3 runs:

- Full read of the folder: 295 ms.
- Re-check of one name: 50.8 microseconds.
- Sync with 1,500 new names that sort at the front of the list: 123 ms, 0.418 of a full read.
- Sync with 2,000 new names: 158 ms, 0.537 of a full read, over the rule that a sync must cost at most half of a full read.

The change limit per sync is therefore **1,500**. A sync above it is answered with a full read. The other limits are 4,096 pending names and 1 MiB of pending name bytes; above either, the recorded names are discarded and the next sync is a full read. Nothing is applied partially.

## Native tests

The tests that use a real folder and the real change notification are marked ignored and run on their own: the change tracker (11 tests) and the read worker (14 tests) were run on the Windows development machine with `-- --ignored` and passed when the tasks that added them were finished. They were not run again for this record.

## Automated checks

Run once on the Windows development machine with the version already at 1.10.0. No CI workflow result is claimed.

- Typecheck passed. Production build passed (the existing warning about a chunk above 500 kB only).
- Vitest: 65 files, 801 tests passed. Node/security scripts: 27 passed. `node scripts/test-security.mjs` passed.
- Rust formatting check (`cargo fmt -- --check`) passed. `cargo clippy --locked --all-targets -- -D warnings` and `cargo clippy --locked --all-targets --features desktop -- -D warnings` reported 0 warnings. Both were run on Windows only.
- `cargo test --locked`: library 657 passed, 48 ignored; all 16 test runs that report a result together 737 passed, 0 failed, 50 ignored. This includes the 4 relay tests in `tests/sync_relay.rs`. The first full run of the library tests passed; a second run, made while other work loaded the machine, failed four timing-sensitive tests (two in `file_operations::copy_scheduler_tests`, one in `file_operations::move_tree_tests`, one in `broker::native_launch::tests`) that passed when run again, and a third full run passed. The cause was not investigated. `cargo test --locked --features desktop` was not run for this record.
- Browser (Playwright): 432 tests at the time the last test commit was made, including 3 new ones in `tests/browser/incremental-watch.spec.ts` (among them selection, focus and scroll surviving a sync, and a row removed above the selection). The suite was not run again for this record.
- The release-date test `the_shipped_changelog_dates_the_current_version` passed as part of `cargo test --locked`. The date `## 1.10.0 — 2026-12-10` is the preparation date; the owner changes it if the release is published on another day, and the window title shows it.

Known flaky tests seen during this work: `tests/browser/explorer-usability.spec.ts:85`, `tests/browser/shell-menu.spec.ts:95`, `tests/browser/shell-menu-warm.spec.ts:36` and `:52`, `tests/browser/file-transfer.spec.ts:115`, `tests/browser/project-tabs-order.spec.ts:176`, and the Rust test `folder_recycle::tests::relocation_evidence_requires_root_children_and_original_absence`. Their causes were not fixed.

## Not done

Everything under this heading is 하지 않음 and is the owner's desktop checklist, to be done on an installed build or with `npm run desktop:dev`. None of it was run before this record was written.

- [ ] 하지 않음: 1. 설정을 켜고 로컬 폴더에서 탐색기로 파일 만들기·이름 바꾸기·지우기 → 1초 안에 목록 반영, 선택·스크롤 유지.
- [ ] 하지 않음: 2. 압축 풀기처럼 수천 개를 한꺼번에 만들기 → 목록이 한 번 전체 다시 읽히고 결과가 맞음.
- [ ] 하지 않음: 3. 보고 있는 폴더 자체의 이름을 탐색기에서 바꾸기 → 목록이 비지 않고 지금과 같은 오류·안내.
- [ ] 하지 않음: 4. 정렬을 크기순으로 두고 쓰는 중인 파일(예: 다운로드) → 자리를 옮김.
- [ ] 하지 않음: 5. 네트워크 드라이브 또는 `\서버\공유` → 지금처럼 전체 다시 읽기.
- [ ] 하지 않음: 6. 설정을 끄면 1.9.0과 같은 동작.
- [ ] 하지 않음: 7. 4분할에서 10분 사용 후 `projectpane-read-worker` 프로세스 수: 읽기 4, 감시 1(`CommandLine`의 `--watch`로 구분).
- 하지 않음: Windows 11 and a NAS (not available), installing the 1.10.0 package, upgrading through the updater, and memory and performance measurements of an installed app. Final gate results of the release build (signing, package smoke, publication) are recorded at release.
