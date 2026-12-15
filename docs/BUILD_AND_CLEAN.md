# SeonTerm 빌드 및 관리 가이드

SeonTerm(Tauri 2 + Rust + Svelte 5)의 실행·빌드·정리 방법입니다. 모든 명령은 프로젝트 최상위 폴더에서 실행합니다.

## 0. 처음 준비 (PC마다 한 번)

| OS | 필요한 것 |
|---|---|
| Windows | Node.js LTS, Rust(rustup), Visual Studio 2022 Build Tools(C++ 도구) — WebView2는 Windows 11에 기본 포함 |
| macOS | Node.js LTS, Rust(rustup), Xcode Command Line Tools (`xcode-select --install`) |

```bash
npm install        # 패키지 설치 (OS가 바뀌면 node_modules를 지우고 다시)
```

## 1. 개발 모드

```bash
npm run tauri dev
```

화면(Svelte) 코드는 저장하면 바로 반영되고, Rust 코드는 저장하면 다시 빌드 후 앱이 재시작됩니다.
첫 빌드는 라이브러리 컴파일 때문에 10분 안팎 걸리고, 이후에는 수 초~수십 초입니다.

기타 명령:

```bash
npm run check      # 화면 코드 타입 검사
npm run notices    # 오픈소스 라이선스 고지 파일(THIRD_PARTY_NOTICES.txt) 다시 생성 — 라이브러리를 바꾼 뒤 실행
```

## 2. 배포 빌드

```bash
npm run tauri build
```

결과물 위치 (`src-tauri/target/release/bundle/` 아래):

| OS | 파일 |
|---|---|
| Windows | `msi/SeonTerm_<버전>_x64_en-US.msi`, `nsis/SeonTerm_<버전>_x64-setup.exe` |
| macOS | `macos/SeonTerm.app`, `dmg/SeonTerm_<버전>_<arch>.dmg` |

각 OS용 설치 파일은 그 OS에서 빌드해야 합니다.

## 3. 정리

```bash
# Rust 빌드 결과물 삭제 (용량 확보에 가장 효과적, 다음 빌드는 처음부터)
cd src-tauri && cargo clean && cd ..
```

`node_modules`, `dist` 폴더는 탐색기/Finder에서 지워도 됩니다. 지운 뒤에는 `npm install`을 다시 하세요.

## 4. 앱 데이터 위치

| 내용 | Windows | macOS |
|---|---|---|
| 세션·폴더·설정 (`sessions.json`) | `%APPDATA%\seonterm\` | `~/Library/Application Support/seonterm/` |
| 기본 로그 폴더 | `%USERPROFILE%\seonterm-logs\` | `~/seonterm-logs/` |
| RDP 디버그 로그 | `%TEMP%\seonterm_rdp.log` | `$TMPDIR/seonterm_rdp.log` |
| RDP에서 받은 파일 (클립보드 파일 복사) | `%TEMP%\SeonTerm-clipboard\` | `$TMPDIR/SeonTerm-clipboard/` |

예전 이름(`sunjterm`) 폴더가 있으면 첫 실행 때 `seonterm` 폴더로 자동 복사됩니다(원본은 그대로 둠).
