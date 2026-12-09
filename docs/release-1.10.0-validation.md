# ProjectPane 1.10.0 validation

This release adds an opt-in setting, "Apply folder changes item by item (experimental, local drives only)", off by default. When it is on and a pane shows a local folder, the read worker records the folder's changes on its own thread. Each sync re-checks the changed names against the folder and the webview applies them to the list item by item instead of reading the whole folder again. A pane that syncs checks at most every second, so a change shows in about 1 second; a pane whose last sync fell back to a full read keeps the usual 3 seconds until a sync applies again. With the setting off, behavior is the same as 1.9.0.

Product commit of the checks below: `3cd4ae8`, the last code commit of the final-review fixes on the `incremental-watch` branch, made after the release preparation commit; the one test added by the documentation commit that follows it (a browser test) is included in the browser run. The code the first checks were run on, before the release preparation commit, was `17e81f6` (a test-only change). Nothing here was checked on an installed app; the figures below are automated checks only, and none of the desktop checks listed under "Not done" was done.

Product build commit: `cfade9c998143a8432efd2c12ac97309eec34d3a`. Built from a fresh clone of clean committed source on 2026-12-10. It differs from the source of the automated checks below (`3cd4ae8`) only by documentation and by browser-test changes (one added test and one test title); after them the incremental browser spec was run again (7 passed). The desktop checks under "Not done" were not done before the release.

## Exact package

- Installer SHA256: `4bf1591bdc7bbb81dc1691879f9cca967e9f739a4c8c7dea7a69b61fd31a4b19`.
- Extracted app SHA256: `cad570820bec3662b72130612b93e18f6a186d1a8a096f269d2cfcd2e9207ee4`.
- Worker SHA256: `68c0865432b80e43fa5e81911163a222f2b15e184d0b578317320591f50d08de`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.9.0 did. The extracted NSIS payload matched the compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources passed; no duplicate destinations or local build paths were found. The actual updater plugin verified the signed package and rejected a tampered package and a wrong version (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded, and its main window title was `ProjectPane 1.10.0 · 2026-12-10`. It created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.3 seconds, and the app log had no error lines. The new setting was not turned on in this smoke.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.10.0).

After publication on 2026-12-10, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 1.10.0. The actual updater download test against the published feed matched the verified local package (1 passed). No installed app was upgraded through the updater.

## Limits and measurements

Measured with a release build on a folder of 96,000 files, median of 3 runs:

- Full read of the folder: 295 ms.
- Re-check of one name: 50.8 microseconds.
- Sync with 1,500 new names that sort at the front of the list: 123 ms, 0.418 of a full read.
- Sync with 2,000 new names: 158 ms, 0.537 of a full read, over the rule that a sync must cost at most half of a full read.

The change limit per sync is therefore **1,500**. A sync above it is answered with a full read. The other limits are 4,096 pending names and 1 MiB of pending name bytes; above either, the recorded names are discarded and the next sync is a full read. Nothing is applied partially.

## Native tests

The tests that use a real folder and the real change notification are marked ignored and run on their own. `cargo test --locked --lib worker:: -- --ignored --test-threads=1 --skip measure_ --skip real_clipboard` was run once on the Windows development machine after the final-review fixes: 14 passed, 0 failed. Tests whose names contain `measure_` were not run again; their figures above are from the earlier release build.

## Automated checks

Run once on the Windows development machine with the version already at 1.10.0. No CI workflow result is claimed.

- Typecheck passed. Production build passed (the existing warning about a chunk above 500 kB only).
- Vitest: 65 files, 802 tests passed. Node/security scripts: 27 passed. `node scripts/test-security.mjs` passed.
- Rust formatting check (`cargo fmt -- --check`) passed. `cargo clippy --locked --all-targets -- -D warnings` and `cargo clippy --locked --all-targets --features desktop -- -D warnings` reported 0 warnings. Both were run on Windows only.
- `cargo test --locked`: library 659 passed, 48 ignored; all 18 test runs that report a result together 739 passed, 0 failed, 50 ignored. This includes the 4 relay tests in `tests/sync_relay.rs`. `cargo test --locked --features desktop`: library 659 passed, 48 ignored; desktop binary 45 passed, 4 ignored; all 19 test runs that report a result together 784 passed, 0 failed, 54 ignored. Both were run on their own with nothing else running. Earlier in this work, one library run made while other work loaded the machine failed four timing-sensitive tests (two in `file_operations::copy_scheduler_tests`, one in `file_operations::move_tree_tests`, one in `broker::native_launch::tests`) that passed when run again; the cause was not investigated. `cargo clippy --locked --lib --target x86_64-unknown-linux-gnu -- -D warnings` reported 0 warnings.
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): one full run of 436 tests, 434 passed and 2 failed, run on its own with no Rust check running. The failures were `explorer-usability.spec.ts:85` and `shell-menu.spec.ts:95`, both known timing-sensitive tests; both passed when run again alone (2 passed). The incremental-watch spec has 7 tests, among them selection, focus and scroll surviving a sync, a row removed above the selection, and one that turns the setting on through the Settings dialog with a folder open.
- The release-date test `the_shipped_changelog_dates_the_current_version` passed as part of `cargo test --locked`. The date `## 1.10.0 — 2026-12-10` is the preparation date; the owner changes it if the release is published on another day, and the window title shows it.

Known flaky tests seen during this work: `tests/browser/explorer-usability.spec.ts:85`, `tests/browser/shell-menu.spec.ts:95`, `tests/browser/shell-menu-warm.spec.ts:36` and `:52`, `tests/browser/file-transfer.spec.ts:115`, `tests/browser/project-tabs-order.spec.ts:176`, and the Rust test `folder_recycle::tests::relocation_evidence_requires_root_children_and_original_absence`. Of these, `explorer-usability.spec.ts:85` and `shell-menu.spec.ts:95` failed in the runs above. Their causes were not fixed.

## Final-review fixes

The final review of the branch led to these changes, made after the release preparation commit:

- With the setting on, a pane whose listing is in the error state is read again when `sync` is asked for it outside the watch binding (window focus return, an operation that finished), as it is with the setting off. A load, view change or replacement already in flight is left alone and still answers busy.
- A change tracker that has failed is dropped at the start of the next worker request that is not a sync, so its folder handle is released while the folder is still shown. The sync that follows then answers "not tracked" instead of "tracker failed"; both lead to a full read.
- A sync reply is refused when it applies more than 1,500 changes (the sync limit) or applies any change while asking for a full read, in the Rust validation and in the webview schema.
- Turning the setting on was tested with the browser fixture and IPC call counting: it does not re-read the open folder (no new `start_listing`, no `sync_listing`). The first change after turning it on is read in full once, with change tracking requested, and later changes are synced. The user guide and the code comment said the toggle re-reads every open pane once; both now say what happens. This was checked against the fixture, not on a desktop build.
- The commit named above as the one before release preparation, the browser-test counts, the UNC example and the wording about what was checked were corrected in this record, and an eighth owner check was added.

## Not done

Everything under this heading is 하지 않음 and is the owner's desktop checklist, to be done on an installed build or with `npm run desktop:dev`. None of it was run before this record was written.

- [ ] 하지 않음: 1. 설정을 켜고 로컬 폴더에서 탐색기로 파일 만들기·이름 바꾸기·지우기 → 1초 안에 목록 반영, 선택·스크롤 유지.
- [ ] 하지 않음: 2. 압축 풀기처럼 수천 개를 한꺼번에 만들기 → 목록이 한 번 전체 다시 읽히고 결과가 맞음.
- [ ] 하지 않음: 3. 보고 있는 폴더 자체의 이름을 탐색기에서 바꾸기 → 목록이 비지 않고 지금과 같은 오류·안내.
- [ ] 하지 않음: 4. 정렬을 크기순으로 두고 쓰는 중인 파일(예: 다운로드) → 자리를 옮김.
- [ ] 하지 않음: 5. 네트워크 드라이브 또는 `\\서버\공유` → 지금처럼 전체 다시 읽기.
- [ ] 하지 않음: 6. 설정을 끄면 1.9.0과 같은 동작.
- [ ] 하지 않음: 7. 4분할에서 10분 사용 후 `projectpane-read-worker` 프로세스 수: 읽기 4, 감시 1(`CommandLine`의 `--watch`로 구분).
- [ ] 하지 않음: 8. 설정을 켠 채 FAT32·exFAT USB 드라이브의 폴더를 목록에 띄우고 탐색기에서 그 폴더를 지운 뒤, 같은 이름의 폴더를 다시 만들 수 있고 드라이브를 안전하게 제거할 수 있는지 확인.
- 하지 않음: Windows 11 and a NAS (not available), installing the 1.10.0 package, upgrading through the updater, and memory and performance measurements of an installed app. Final gate results of the release build (signing, package smoke, publication) are recorded at release.
