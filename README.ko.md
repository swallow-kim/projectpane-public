# ProjectPane

[English](README.md) | **한국어**

프로젝트 단위로 정리하는 Windows용 경량 멀티패널·멀티탭 파일 탐색기입니다. 프로젝트마다 루트 폴더를 정해 두면 패널·탭·폴더 구성을 기억하므로, 탐색기 창을 여러 개 열어 두지 않고 클릭 한 번으로 작업을 오갈 수 있습니다.

![폴더 트리와 패널 3개, 보라색 프로젝트가 열린 ProjectPane 2.1](docs/images/main-light.png)

현재 버전은 **2.4.0**입니다. 처음이라면 설치, 첫 프로젝트, 알려진 제약, 문제 보고 방법을 담은 [시작하기](docs/getting-started.ko.md)([English](docs/getting-started.md))부터 보세요. 바뀐 점은 [변경 내역](CHANGELOG.md), 모든 화면 요소의 설명은 [사용·복구 안내](docs/user-guide.md)를 참고하세요.

## 주요 기능

- **창이 아니라 프로젝트로.** 프로젝트마다 루트 폴더, 탭과 화면 배치, 필요하면 저장해 두는 프리셋이 있습니다. 여러 드라이브를 오가는 프로젝트는 **내 PC**(드라이브·네트워크 위치·WSL 배포판 목록)를 루트로 쓸 수 있고, 어느 드라이브에서든 맨 위에서 Alt+↑를 누르면 내 PC가 나옵니다. 상단 프로젝트 탭으로 전환하며 창 제목에 열린 프로젝트 이름이 표시됩니다.
- **최대 4패널.** 1·2·3(긴 패널 왼쪽 또는 오른쪽)·4패널을 상단의 배치 그림 버튼으로 고르고, 패널마다 폴더 탭을 32개까지 엽니다.
- **SSH 서버도 같은 패널에서.** 내 PC에서 서버를 열면 서버 폴더가 일반 탭처럼 열립니다. 이 PC와 서버, 서버와 서버 사이를 복사·붙여넣기와 드래그로 주고받고, 서버의 파일은 VS Code나 메모장으로 열어 저장하면 서버에 올라갑니다. 서버에서 바로 압축하고 풀며, 서버의 파일을 탐색기로 끌어다 놓을 수도 있습니다. 접속에는 Windows의 OpenSSH와 `~/.ssh`의 키·설정을 그대로 쓰고, 비밀번호는 원할 때만 Windows 자격 증명 관리자에 저장합니다. 쓰는 방법은 [SSH 서버](docs/user-guide.md#ssh-서버)에 있습니다.
- **필요할 때만 켜는 폴더 트리.** Ctrl+Shift+E를 누르면 패널 왼쪽에 활성 패널을 따라가는 폴더 트리가 나타납니다. 기본은 꺼짐이고 프로젝트마다 따로 켜며, 펼친 폴더만 읽습니다.
- **색인 없는 파일 찾기.** Ctrl+Shift+F로 프로젝트 루트 아래의 파일·폴더 이름을 입력하는 대로 찾습니다. 백그라운드 작업이나 색인은 없습니다.
- **두 폴더 비교.** Ctrl+Shift+D로 두 패널의 다른 항목(한쪽에만, 더 최신, 크기 다름, 종류 다름)을 표시하고 다른 항목만 선택해 복사할 수 있습니다.
- **신중한 파일 작업.** 복사·잘라내기·붙여넣기는 탐색기 클립보드와 함께 동작하며, 이 PC의 파일은 덮어쓰지 않습니다. 이름이 겹치면 복사할 때는 건너뛰기나 다른 이름을 고르고, 옮길 때는 옮기지 않고 알립니다. 덮어쓰기는 서버로 복사할 때만 고를 수 있습니다. **새 파일**은 원하는 이름과 확장자로 빈 파일을 만듭니다. 한 프로젝트에서 잘라낸 항목을 다른 프로젝트에 붙여넣을 수 있습니다. 삭제와 드래그 이동은 먼저 확인하고, 오래 걸리는 복사·삭제는 진행을 보며 취소할 수 있는 작업으로 실행하고 결과를 기록합니다.
- **우클릭 한 번으로 터미널과 편집기.** 패널의 빈 곳을 우클릭해 현재 폴더를 탐색기, PowerShell, VS Code, Visual Studio로 열고, 파일을 골라 우클릭하면 함께 엽니다. 설정에 설치된 프로그램이 나오므로 Git Bash나 알집처럼 메뉴에 표시할 것을 직접 고르며, 알집의 하위 메뉴도 그대로 나옵니다.
- **Windows 연동.** Windows 파일 형식 아이콘, Windows 우클릭 메뉴(Shift+우클릭), 연결 프로그램, 속성, 탐색기에서 보기, 탐색기에서 끌어 온 파일 복사, ZIP 압축·해제, 7-Zip·WinRAR·반디집으로 전달.
- **화면에 맞게.** 밝게·어둡게·시스템 테마, Windows 고대비 지원, 프로젝트별 색, 한국어·영어.
- **업데이트는 사용자가 결정.** 하루 한 번 새 버전을 확인하고, 다운로드와 설치는 각각 사용자가 선택합니다. 설치는 파일 작업이 끝나고 열린 프로젝트가 저장된 뒤에만 시작합니다.

![어두운 테마](docs/images/main-dark.png)

![패널 빈 곳의 우클릭 메뉴: PowerShell 7, VS Code, Visual Studio](docs/images/empty-space-menu.png)

![두 패널 비교: 다른 항목에 표시가 붙습니다](docs/images/compare.png)

![패널의 내 PC: 드라이브, 네트워크 위치, WSL 배포판 (내 PC를 루트로 쓰는 프로젝트)](docs/images/this-pc.png)

## 다운로드와 설치

[GitHub Releases](https://github.com/swallow-kim/projectpane-public/releases/latest)에서 최신 Windows x64 설치 파일과 SHA256을 받습니다. 관리자 권한 없이 현재 사용자에게만 `%LOCALAPPDATA%\ProjectPane`에 설치됩니다. 설치한 앱은 맨 위 줄의 **업데이트 확인** 버튼(아래 화살표)으로 업데이트합니다.

설치 파일에는 Authenticode 서명이 없어 처음 실행할 때 Windows SmartScreen 경고가 나올 수 있습니다. 업데이트 패키지는 updater 서명으로 검증합니다. 이전 버전 위에 설치해도 프로젝트·설정·작업 기록은 유지됩니다.

**1.x에서 올리는 경우:** 2.0.0은 프로젝트를 1.x가 읽을 수 없는 새 형식으로 저장하므로 이후 1.x로 되돌릴 수 없습니다. 되돌릴 여지를 남기려면 올리기 전에 `%LOCALAPPDATA%\com.swallowkim.projectpane\foundation` 폴더를 복사해 두세요. 자세한 내용은 [2.0.0 업그레이드 안내](CHANGELOG.md#200--2026-12-11)에 있습니다.

**2.3.x~2.0.x로 되돌리는 경우:** 2.4.0을 비롯해 2.1.1 이후 버전이 저장한 프로젝트는 2.0.x까지 모두 읽을 수 있습니다. 루트가 서버 폴더인 프로젝트는 2.3.x 이하에서, 루트가 내 PC인 프로젝트는 2.1.x 이하에서 프로젝트 파일에 적힌 드라이브(보통 `C:\`)가 루트인 프로젝트로 열립니다. 서버 탭은 2.3.x와 2.2.0에서는 내 PC로, 그보다 이전 버전에서는 빈 탭으로 보입니다. 폴더 트리나 **새 파일**을 쓴 뒤 2.0.x가 읽지 못하는 작업 상태와 작업 기록을 남긴 버전은 2.1.0뿐이며, 2.1.1이 작업 기록은 시작할 때, 프로젝트는 처음 열 때 바로잡습니다. 자세한 내용은 [2.1.1 업그레이드 안내](CHANGELOG.md#211--2026-12-16)에 있습니다.

1.2.1 이하에는 updater가 없으므로 새 버전을 한 번 수동으로 설치해야 합니다. [업데이트 동작·실패 복구](docs/updater.md)와 [설치·배포](docs/distribution.md)를 참고하세요.

## 시스템 요구 사항

- Windows 10 또는 Windows 11, x64.
- Microsoft Edge WebView2 Runtime. Windows 11과 최신 Windows 10에는 이미 들어 있으며, 없으면 설치 프로그램이 Microsoft에서 받습니다.
- SSH 서버를 쓸 때만: Windows의 OpenSSH 클라이언트 **8.6 이상**. 없으면 Windows 설정의 ‘선택적 기능’에서 ‘OpenSSH 클라이언트’를 추가하고, 오래됐으면 Windows를 업데이트하거나 새 OpenSSH를 설치합니다.

주요 개발·검증 환경은 Windows 10 x64이며, Windows 11에서도 실제로 쓰고 있습니다. 실제 한국어 IME, Snap, 다중 모니터 DPI, 탐색기와의 실제 드래그 앤 드롭은 검증을 마치지 않았습니다. [검증 범위](docs/validation.md)를 확인하세요.

## 단축키

| 키 | 기능 |
| --- | --- |
| Ctrl+Shift+P | 빠른 이동: 프로젝트, 열린 탭, 즐겨찾기, 최근 폴더, 명령 |
| Ctrl+Shift+F | 프로젝트(또는 보고 있는 서버 폴더)에서 파일 찾기 |
| Ctrl+Shift+D | 두 패널 비교 켜기/끄기 |
| Ctrl+Shift+E | 폴더 트리 표시/숨기기 |
| Ctrl+L, F6 / Shift+F6 | 주소 편집, 다음/이전 패널 |
| Alt+← / → / ↑, Backspace | 뒤로, 앞으로, 상위 폴더 / 뒤로 |
| F5 | 새로 고침 |
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | 새 탭, 탭 닫기, 닫은 탭 복원 |
| Ctrl+C, Ctrl+X, Ctrl+V | 복사(Windows 클립보드에도), 잘라내기(앱 안에서만), 붙여넣기(같은 폴더에서는 복사본 만들기) |
| Ctrl+Shift+C | 절대경로(서버에서는 서버 경로)를 텍스트로 복사 |
| F2 | 목록에서 이름 변경(Enter 적용, Esc 취소) |
| Delete, Shift+Delete | 휴지통으로 보내기, 영구 삭제(둘 다 먼저 확인). 서버에는 휴지통이 없어 둘 다 영구 삭제 |
| Alt+Enter | Windows 속성 |
| Shift+F10, 메뉴 키 | 선택 항목의 앱 메뉴 |
| Shift+우클릭, Ctrl+Shift+F10 | 선택 항목의 Windows 메뉴 |
| Ctrl+Shift+← / → (프로젝트 탭에서) | 프로젝트 탭 순서 변경 |

파일 목록에서 글자를 입력하면 이름 필터가 시작되고 Esc로 비웁니다. 설정에서 입력한 글자로 시작하는 이름으로 이동하도록 바꿀 수 있습니다.

## 지원 범위와 제한

- Windows↔WSL 복사와 같은 WSL 배포판·볼륨 안의 이동을 지원합니다. 다른 드라이브로의 폴더 이동은 양쪽 모두 로컬 고정 NTFS인 일반 폴더로 제한합니다.
- 다른 프로그램에서 잘라낸 항목의 이동(복사로 권함), Windows↔WSL 이동, 다른 WSL 배포판·일반 네트워크 간 이동, 이 PC의 폴더 병합·덮어쓰기, 일반 Undo는 지원하지 않습니다. 취소는 이미 끝난 작업을 되돌리지 않으며, 결과가 불확실한 작업은 자동으로 다시 실행하지 않습니다.
- SSH 서버: 이 PC와 서버 사이, 서로 다른 서버 사이에서는 옮길 수 없고 복사만 됩니다. 서버에서 지운 것은 휴지통으로 가지 않습니다. 서버 폴더는 저절로 갱신되지 않아 F5를 누르거나 앱으로 돌아올 때 다시 읽습니다. 탐색기에서 큰 파일을 덮어쓰며 받다가 연결이 끊기면 이 PC의 원래 파일이 사라질 수 있습니다. 앱 안 터미널은 없고, 서버 탭에서는 Windows 메뉴와 Everything을 쓸 수 없습니다.
- 대용량 폴더를 반복 탐색할 때 250 MiB 메모리 목표를 넘는 문제는 알려진 이슈로 남아 있습니다.

## 빌드

Node 24, 저장소에 고정된 Rust 도구 체인, Windows MSVC C++ Build Tools와 Windows SDK가 필요합니다. 실행에는 WebView2 Runtime이 필요합니다.

```sh
npm ci
npm run typecheck
npm test
npm run build
npx playwright install chromium
npm run test:browser
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --features desktop --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml --features desktop --lib
npm run desktop:build
```

`npm run desktop:dev`는 실제 파일 시스템을 사용하는 데스크톱 앱을 시작합니다. `npm run dev`는 파일에 접근하지 않는 브라우저 미리 보기 화면만 제공하며, 브라우저 시험이 여기에 시험용 데이터를 넣어 사용합니다. 시험에는 전용 합성 파일만 사용하세요. 설치·제거·네이티브 입력 시험은 위 자동검사에 포함되지 않습니다.

Windows 산출 경로는 `src-tauri/target/release/bundle/nsis/`입니다. 빌드는 설치를 실행하지 않습니다. WebView2가 포함된 오프라인 설치판과 Windows Authenticode 코드 서명은 제공하지 않습니다. Updater의 암호학적 서명은 Windows 코드 서명과 별개입니다. [설치·배포 요구사항](docs/distribution.md)을 확인하세요.

서명 설치 패키지를 만드는 `npm run desktop:build`에는 별도로 보관한 updater 서명키가 필요합니다. 공개 소스에는 개인키가 없습니다. 서명 없는 로컬 확인용 패키지의 설정 방법은 [배포 문서](docs/distribution.md#로컬-빌드와-배포-준비)를 참고하세요.

이 [공개 소스 저장소](https://github.com/swallow-kim/projectpane-public)에는 기존 비공개 개발 이력·시험 원본이 포함되어 있지 않습니다.

## 문서와 라이선스

- [시작하기](docs/getting-started.ko.md)([English](docs/getting-started.md)), [사용·복구 안내](docs/user-guide.md), [변경 내역](CHANGELOG.md)
- [업데이트 동작](docs/updater.md), [설치·배포](docs/distribution.md), [검증 범위](docs/validation.md)
- [아키텍처](docs/architecture.md), [UI 규칙](docs/design-system.md), [후속 단계](docs/post-v1-phases.md)
- 배포 검증 기록: [2.3.2](docs/release-2.3.2-validation.md), [2.3.1](docs/release-2.3.1-validation.md), [2.3.0](docs/release-2.3.0-validation.md), [2.2.0](docs/release-2.2.0-validation.md), [2.1.1](docs/release-2.1.1-validation.md), [2.1.0](docs/release-2.1.0-validation.md), [2.0.2](docs/release-2.0.2-validation.md), [2.0.1](docs/release-2.0.1-validation.md) 및 `docs/`의 이전 기록
- [MIT 라이선스](LICENSE), [제3자 고지](THIRD_PARTY_NOTICES.md)
- [의존성 목록](docs/dependency-licenses-2.4.0.md), [원문 고지 모음](docs/third-party-license-texts.md)

ProjectPane 소유 코드·문서는 MIT입니다. 제3자 코드·아이콘(Fluent UI System Icons, MIT)·SDK·설치 도구에는 각각의 원래 조건이 적용됩니다.
