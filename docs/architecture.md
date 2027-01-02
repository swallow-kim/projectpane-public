# 아키텍처

ProjectPane은 React·TypeScript 프런트엔드와 Tauri·Rust 데스크톱 호스트, 별도 읽기 worker로 구성됩니다. SSH 서버(2.4.0)에는 Windows에 있는 `ssh.exe`를 실행해 접속합니다.

## 경계

- src/app: 창 레이아웃, 프로젝트·패널 구성과 전역 UI.
- src/features/explorer: 탭·탐색·선택·필터·가상 목록·페이지 캐시·키보드 입력.
- src/features/tree: 폴더 트리의 상태 모델·화면·대상 패널 연결.
- src/features/projects: 프로젝트 저장·복원·프리셋과 종료 흐름.
- src/features/operations: 파일 작업 준비·실행·진행·결과 및 드롭 처리.
- src/features/remote: SSH 서버의 목록·로그인·탭·주고받기·편집 화면.
- src/shared: IPC 계약과 입력·응답 검증.
- src-tauri/src/domain: 경로·식별자·오류·목록·파일 작업 계약.
- src-tauri/src/services: 목록 broker, 프로젝트·파일 작업 서비스와 실행 수명.
- src-tauri/src/services/remote: 서버 연결과 서버 폴더의 목록·전송·관리·편집·트리·찾기.
- src-tauri/src/platform: worker 통신, 파일 시스템·Windows Shell/COM, 감시.
- src-tauri/src/platform/ssh: `ssh.exe` 찾기와 실행, 로그인 질문 전달, `~/.ssh/config`의 이름 읽기, 터미널.
- src-tauri/src/persistence: 설정·프로젝트·작업 기록·복구, 서버 목록과 편집 기록 저장.
- src-tauri/src/desktop: Tauri 명령과 서비스 조립·창 수명.
- src-tauri/src/bin/read-worker.rs: 별도 읽기 프로세스.

## 목록과 반응성

폴더 열거는 worker에서 수행하고 UI는 필요한 표시 창만 요청합니다. 스냅샷 identity와 view revision으로 오래된 정렬·필터·탐색 응답을 구분합니다. 페이지 캐시와 가상 목록의 표시 행을 제한하며, 전체 목록을 DOM에 만들지 않습니다. 폴더 크기를 재귀 계산하거나 디스크를 상시 색인하지 않습니다.

감시 이벤트와 명시적 새로고침은 기존 목록 수명 계약을 따릅니다. 데이터 준비 중에는 오래된 선택에 대한 파일 작업을 막습니다. worker와 호스트는 같은 빌드로 배포해야 합니다.

### 폴더 트리

트리는 패널 번호가 아니라 **트리 id**로 구분합니다. 지금은 창 왼쪽의 트리 하나만 그리지만, 아래 구조는 여러 트리를 전제로 합니다.

- 상태: `FolderTreeModel`을 트리마다 하나씩 만듭니다. 루트, 펼친 폴더, 키보드 위치, 읽기 대기열이 그 안에 있으며 패널을 모릅니다.
- 대상: `FolderTree`는 따라갈 위치(`target`)와 이동 명령(`open`)을 props로 받습니다. 패널은 트리가 보일 때만 `TreeTargets`에 현재 폴더와 목록 갱신을 알립니다.
- 읽기: `services/folder_trees.rs`가 트리 id마다 worker를 하나씩 두고, `read_tree_folder`는 한 폴더의 바로 아래 폴더 이름만 읽습니다. worker는 첫 읽기에 시작하고 10초 쉬거나 트리를 숨기면 끝납니다. 단계마다 8초, 한 번의 읽기에 30초 제한이 있으며 새 읽기는 같은 트리의 앞선 읽기를 끝냅니다.
- 갱신: 펼칠 때, F5, 대상 패널이 같은 폴더를 다시 나열했을 때만 읽습니다. 감시 경로를 추가하지 않습니다.
- 저장: 앱 화면 설정(WebView `localStorage`)의 `projectpane.trees.v1.<프로젝트 id>`에 트리 목록을 두며 항목마다 `id`, `placement`, `visible`, `width`를 둡니다. `placement`는 `{kind: "window"}` 또는 `{kind: "pane", pane}`이고 자리마다 하나입니다. 앱은 `window`만 그리고 `pane`은 그대로 보존합니다. 프로젝트·작업 상태 파일에는 쓰지 않습니다. 2.1.0이 작업 상태에 남긴 `trees`는 읽어서 이어받고, 프로젝트를 처음 열 때 파일에서 뺍니다.
- 저장 호환: 2.0.x는 모르는 필드나 작업 종류가 하나라도 있으면 문서 전체를 거부합니다. `domain/readable_by_2_0.rs`의 테스트가 프로젝트·작업 상태·작업 기록에 2.0.2가 아는 것만 쓰는지 확인합니다.

패널 안의 트리를 추가하려면 `toggle({kind: 'pane', pane})`로 기록을 만들고, 해당 패널 자리에 `PaneFolderTree`를 그 패널 번호로 배치합니다. worker, 모델, 저장 형식은 바꾸지 않습니다.

### 읽기 worker 미리 띄우기 (2.0 결정: 하지 않음)

시작할 때 읽기 worker를 미리 띄워 두면 패널의 첫 목록이 얼마나 빨라지는지 재어 보았습니다. 측정은 `src-tauri/tests/worker_prespawn_measure.rs`(수동 실행, `cargo test --release --locked --test worker_prespawn_measure -- --ignored --nocapture`)로, 릴리스 빌드의 실제 worker와 broker를 써서 파일 200개 폴더의 첫 목록을 30번씩 쟀습니다(2026-12-10, 이 개발 PC, Windows 10, 파일 캐시가 데워진 상태, 3회 실행).

| 경우 | 첫 목록 중앙값 | p90 |
| --- | --- | --- |
| worker 없음(목록과 함께 시작) | 38.9–39.1 ms | 39.6–43.4 ms |
| 대기 중인 worker 있음 | 1.3 ms | 1.5–1.6 ms |
| 차이(중앙값) | 37.5–37.7 ms | |

대기 중인 유휴 worker 하나의 메모리는 작업 집합 7.5 MB, 전용 메모리 1.9–2.0 MB입니다.

기준은 첫 목록에서 50 ms 넘게 빨라지고 추가 메모리가 15 MB 미만일 때 구현하는 것이었습니다. 메모리 조건은 맞지만 이득이 약 38 ms로 기준에 못 미치고, 패널마다 첫 목록 한 번에만 해당합니다(그 뒤 목록은 같은 worker를 다시 씁니다). 그래서 지금처럼 첫 목록을 요청할 때 worker를 시작합니다. 부팅 직후처럼 실행 파일이 캐시에 없으면 시작 비용이 더 클 수 있으나 이 측정에는 포함하지 않았습니다.

## 파일 작업과 저장

목록이 준비되지 않은 동안 누른 단축키는 패널마다 누른 순서대로 보관했다가(`list-keys.ts`, `FileList.tsx`) 목록이 준비되면 하나씩 실행하고, 3초 안에 준비되지 않으면 버리고 알립니다. 복사와 잘라내기에는 누른 순서대로 번호를 붙입니다(`use-file-transfer.ts`). 기다리던 붙여넣기는 누를 때의 복사나 잘라내기가 그대로 남아 있을 때만 실행하고, 먼저 누른 복사나 잘라내기는 나중에 누른 것을 대신하지 않습니다. 앱의 복사·잘라내기 기록은 프로젝트를 바꿔도 유지됩니다.

파일 작업은 목록 읽기와 분리됩니다. 입력 경로·원본 식별·충돌·링크·허용 작업 범위를 내부에서 검증합니다. 일반 비충돌 복사와 잘라낸 항목의 붙여넣기는 확인창 없이 실행하며, 삭제와 패널 사이 드래그 이동, 대상을 직접 정하는 이동은 확인합니다. 작업 기록 하나는 256KB 미만이어야 하므로, 이동과 일반 복사에서 경로가 길어 모든 항목의 대상을 적을 수 없으면 첫 항목의 대상만 적습니다. 원본 목록도 들어가지 않거나, 항목마다 대상 폴더가 다른 드라이브 간 폴더 이동에서 기록이 넘치면 시작 전에 거절합니다. 결과는 완료·실패·취소·부분 성공·불명 상태를 구분하고 불명 작업을 자동 재실행하지 않습니다.

프로젝트 프리셋과 마지막 세션은 별개입니다. 저장 응답 확인과 파일 작업 종료 상태를 확인한 뒤 정상 종료합니다. 설치 중 실행 중인 앱을 강제 종료하지 않습니다. 외부 MOVE 실험 코드는 시험 전용이며 제품에서 비활성입니다.

## SSH 서버

### 연결과 로그인

- SSH를 앱 안에 구현하지 않습니다. Windows의 `ssh.exe`(8.6 이상)를 창 없이 `-s … sftp`로 실행하고 표준 입출력으로 SFTP를 주고받습니다(`platform/ssh/{installed,launch}.rs`, `russh-sftp`). `ssh.exe`는 앱과 함께 끝나는 job 안에서 돕니다. 포트 전달, 에이전트 전달, 설정 파일의 `RemoteCommand`와 `LocalCommand`는 끕니다.
- 로그인 질문은 `ssh.exe`가 `SSH_ASKPASS`로 부르는 앱의 도우미가 받아, 이 Windows 계정만 열 수 있는 파이프로 앱에 넘깁니다(`askpass.rs`, `pipe.rs`). 저장한 비밀번호를 쓸지 사람에게 물을지는 `services/remote/logins.rs`가 정합니다.
- 비밀번호는 Windows 자격 증명 관리자에만 있습니다(`platform/credentials.rs`). `servers.json`에는 그 항목의 이름만 있고, 창에는 저장한 것이 있는지만 알려 줍니다.
- `RemoteHub`(`services/remote/mod.rs`)가 서버마다 연결 하나를 두고 모든 탭과 프로젝트가 함께 씁니다. 전송과 찾기는 묻지 않고 만들 수 있으면 연결을 하나 더 씁니다. 창은 어느 서버가 탭에 있는지 알려 주고(`server-use.ts`), 쓰는 곳이 없는 연결은 30분 뒤 끊습니다.
- 경로는 `sftp://<서버 이름>/<절대 경로>`로 씁니다. `domain/remote.rs`와 `src/shared/remote-path.ts`가 같은 규칙을 따르며 같은 표(`src-tauri/tests/fixtures/remote-paths.json`)로 시험합니다.

### 목록, 트리, 찾기

- 서버 폴더는 worker가 아니라 앱이 비동기로 읽습니다. `services/{listings,trees,searches}.rs`가 경로를 보고 이 PC와 서버로 나누므로 창이 부르는 명령은 같습니다. 감시와 색인은 없습니다.
- 서버 항목의 id는 이름의 바이트로 만듭니다. 화면에서 똑같이 보이는 이름이 둘 있을 수 있으므로 항목은 이름이 아니라 id로 고릅니다.

### 서버의 파일 바꾸기

- 서버의 파일을 바꾸는 요청은 모두 `services/remote/changes.rs`에서 보냅니다. 답은 됨, 거절, 모름 세 가지이며, 다른 파일에서 보내지 않는지를 시험이 확인합니다.
- 복사는 먼저 계획을 만들어(`scan.rs`, `transfer.rs`) 이름이 겹치면 한 번 묻고, 작업으로 실행합니다(`jobs.rs`). 서버 작업은 메모리에만 둡니다. 작업 기록 파일은 이전 버전도 읽어야 해서 바꾸지 않았습니다.
- 서버에는 다른 이름으로 다 쓴 파일을 원래 이름으로 바꿉니다(`replace.rs`). 내려받는 파일도 다 받은 뒤에 이름을 얻고, 이미 있는 파일을 대신하지 않습니다(`fetch.rs`).
- 편집은 `edits.rs`(편집마다의 흐름), `edit_copies.rs`(이 PC의 사본), `edit_upload.rs`(서버와 비교하고 올리기)로 나뉩니다. 서버에 있는 것이 마지막으로 확인한 내용일 때만 바꾸고, 아니면 묻습니다. 사본은 내용이 서버에 모두 있다고 확인됐거나 사용자가 버렸을 때만 지웁니다.
<!-- 6단계 병합 뒤 확인: 아래 두 줄은 계획만 보고 썼다. 실제 구조와 파일 이름을 맞춘 뒤 이 줄을 지운다. -->
- 앱이 서버에서 명령을 실행하는 것은 압축하기와 풀기, 터미널을 열 때뿐입니다. 압축하기와 풀기는 `ssh.exe`로 `sh -s`를 실행하고 스크립트를 명령줄이 아니라 표준 입력으로 보냅니다.
- 탐색기로 보내는 항목은 파일 경로가 아니라 가상 파일(`CFSTR_FILEDESCRIPTORW`, `CFSTR_FILECONTENTS`)로 넘기고, 끌기는 화면과 다른 스레드에서 처리합니다.

### 저장

- `foundation/servers-v1/servers.json`과 `foundation/remote-edits/index.json`은 2.4.0에서 생긴 파일이며 이전 버전은 읽지 않습니다(`persistence/{servers,edits}.rs`).
- 서버 탭과 서버 루트의 경로는 프로젝트 파일이 아니라 WebView `localStorage`의 `projectpane.remoteTabs.v1.<프로젝트 id>`, `projectpane.remotePresetTabs.v1.<프로젝트 id>`, `projectpane.remoteRoot.v1.<프로젝트 id>`에 둡니다. 2.0.x는 모르는 주소가 든 문서를 거부하기 때문입니다. 프로젝트 루트가 이 PC, 내 PC, 서버 중 어디인지는 `src/features/projects/root-beside.ts` 한 곳에서 정합니다.

## 보안과 검증

Tauri capability는 로컬 main 창에 명시적 앱 명령만 허용합니다. CSP는 로컬 스크립트와 IPC로 제한됩니다. 전체 파일시스템·shell·opener 기본 권한을 부여하지 않습니다. 로그에는 서버의 주소·이름·경로를 남기지 않습니다. Shell 메뉴에서 위임한 외부 명령은 앱의 작업 저널·복구와 구분됩니다.

[검증 범위](validation.md), [사용·복구 안내](user-guide.md), [외부 MOVE 제한](external-move-boundaries.md)을 참고하세요. 모든 파일 시스템 호출이 비동기이거나 모든 Shell 확장이 호환된다는 보장은 하지 않습니다.
