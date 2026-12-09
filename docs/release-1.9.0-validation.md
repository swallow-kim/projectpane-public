# ProjectPane 1.9.0 validation

This release unifies Copy, Cut and Paste. Ctrl+C copies to the app and to the Windows clipboard, so the files also paste in File Explorer. Ctrl+X cuts inside the app only: Windows gets a marker but no file list, so File Explorer cannot paste a cut, and the status line says so. Ctrl+V uses the app's own record when the Windows clipboard still carries the app's marker (a copy starts a copy job, a cut opens the move confirmation) and otherwise copies the files on the Windows clipboard. Items cut in another program are never moved: a confirmation dialog offers a copy and the originals stay. Files copied in File Explorer now paste with Ctrl+V; Explorer marks its copies as "copy or link" and earlier versions accepted only a plain "copy" mark. If the Windows clipboard cannot be read, nothing is pasted. Copy and cut read only the clipboard's change number, so they do not depend on what another program left on the clipboard; if only the Windows write fails, the copy stays usable inside the app with a warning. A cut that was switched to a copy asks again every time it is pasted. The pane menu has Copy, Cut and Paste (plus the two path copies), the toolbar has three buttons, Ctrl+Shift+C copies the absolute path, and Ctrl+Shift+V works like Ctrl+V in this version and will be removed in the next. The changes are listed in the [changelog](../CHANGELOG.md).

Product commit of the checks below: `1ca43d8`, the last code commit of the final-review fixes, made after the release preparation commit that raised the version to 1.9.0. Nothing here was measured on the desktop except the two clipboard round-trip tests under "Not done"; the figures below are automated checks only, and none of the desktop checks listed there was done.

Product build commit: `1e1e298772569f340c34ab7c90af1e181853cc41`. Built from a fresh clone of clean committed source on 2026-12-10. It differs from the source of the automated checks below (`1ca43d8`) by the release-notes commit and by one later change: after Esc, the message mentions the Windows clipboard only when the copy is on it. After that change the typecheck, the production build, Vitest (774 passed), the Node scripts (27 passed) and the full Playwright suite (429 passed) were run again; the Rust checks were not rerun because no Rust file changed. The desktop checks under "Not done" were not done before the release.

## Exact package

- Installer SHA256: `6ff4296548952c8b941c1c9188c10107bc06426bf0daf7ac06f196c4874251ec`.
- Extracted app SHA256: `158855d2dec4f1d7d218fddf2e373229e28e01ab6d06b3dedf419866bf9e6c70`.
- Worker SHA256: `e20d4200bb32df693b664b1e0a29adc992be163276ee1eed597eaf55bc3056c7`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.8.0 did. The extracted NSIS payload matched the compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources passed; no duplicate destinations or local build paths were found. The actual updater plugin verified the signed package and rejected a tampered package and a wrong version (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded, and its main window title was `ProjectPane 1.9.0 · 2026-12-10`. It created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.5 seconds, and the app log had no error lines. The clipboard features were not exercised in this smoke.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.9.0).

After publication on 2026-12-10, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 1.9.0. The actual updater download test against the published feed matched the verified local package (1 passed). No installed app was upgraded through the updater.

## Automated checks

Run once on the Windows development machine with the version already at 1.9.0. No CI workflow result is claimed.

- Typecheck passed. Production build passed (the existing warning about a chunk above 500 kB only).
- Vitest: 65 files, 774 tests passed. Node/security scripts: 27 passed.
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): one full run of 428 tests, 427 passed and 1 failed, run on its own with no Rust check running. The failure was `explorer-usability.spec.ts:85` (a drop hint not visible in time). It passed when run again alone (1 passed). It is recorded as timing-sensitive; its cause was not fixed.
- Rust formatting check (`cargo fmt -- --check`) passed. `cargo clippy --locked --all-targets -- -D warnings` and `cargo clippy --locked --all-targets --features desktop -- -D warnings` reported 0 warnings. Both were run on Windows only.
- `cargo test --locked`: library 602 passed, 35 ignored; all 17 test runs that report a result together 678 passed, 0 failed, 37 ignored. `cargo test --locked --features desktop`: library 602 passed, 35 ignored; desktop binary 45 passed, 4 ignored; all 18 test runs that report a result together 723 passed, 0 failed, 41 ignored. The ignored tests include the `real_clipboard_*` tests, which were not run by these commands.
- The release-date test `the_shipped_changelog_dates_the_current_version` passed. The date `## 1.9.0 — 2026-12-10` is the preparation date and the owner changes it if the release is published on another day; the window title shows it.

Known flaky tests seen during this work: `tests/browser/explorer-usability.spec.ts:85`, `tests/browser/shell-menu.spec.ts:95`, `tests/browser/shell-menu-warm.spec.ts:36`, `tests/browser/file-transfer.spec.ts:115`, and the Rust test `folder_recycle::tests::relocation_evidence_requires_root_children_and_original_absence`. Each failed once during this work and passed when run alone. Only `explorer-usability.spec.ts:85` failed in the runs above. Their causes were not fixed.

## Not done

Everything under this heading is 하지 않음 and is the owner's desktop checklist, except item 10, which was run. None of the rest was run before this record was written.

- 하지 않음: 1. 앱에서 파일 둘 복사 → 탐색기 Ctrl+V로 복사됨.
- 하지 않음: 2. 앱에서 복사 → 앱의 다른 패널 Ctrl+V로 복사 작업이 바로 시작됨.
- 하지 않음: 3. 앱에서 잘라내기 → 탐색기의 붙여넣기가 비활성이거나 아무것도 붙지 않음, 상태 줄 안내 확인.
- 하지 않음: 4. 앱에서 잘라내기 → 앱의 다른 패널 Ctrl+V로 이동 확인창.
- 하지 않음: 5. 앱에서 복사 → 메모장에서 텍스트 복사 → 앱 Ctrl+V: "Windows 클립보드에 붙여넣을 파일이나 폴더가 없습니다".
- 하지 않음: 6. 탐색기에서 잘라내기 → 앱 Ctrl+V: 확인창 → 복사, 탐색기 원본이 남고 흐린 표시가 언제 풀리는지 적기.
- 하지 않음: 7. 탐색기에서 복사 → 앱 Ctrl+V로 복사.
- 하지 않음: 8. Ctrl+Shift+C로 절대경로가 텍스트로 복사됨, Ctrl+Shift+V 안내가 한 번만 뜸.
- 하지 않음: 9. Windows 10과 Windows 11 각각에서 1~8 (Windows 11은 어느 쪽도 확인하지 않음).
- 10. `real_clipboard_*` 테스트: the two tests were run by hand on Windows 10. The flush test read the clipboard sequence number three times, `s1=87 s2=89 s3=89`, so the marker survives the flush. The copy round trip read `published=136 read=137 after_300ms=137` and the cut round trip `143/143/143`. The number the write returns can differ from the number read afterwards, which is why a written record is matched by its marker and not by the number. File Explorer's own drop-effect values were measured as Copy = 5 and Cut = 2.
- 하지 않음: 11. 탐색기에서 파일 복사 → 앱 Ctrl+V로 복사됨 (탐색기의 복사 표시 값 5 처리 확인).
- 하지 않음: 12. 1,024개 초과 잘라내기 → 복사 전환 창 취소 → Ctrl+V: 복사 확인 창이 다시 뜸.
- 하지 않음: installing the 1.9.0 package, clean-machine install, upgrading through the updater, and memory and performance measurements of the installed app. Only the exact packaged native smoke above ran.
