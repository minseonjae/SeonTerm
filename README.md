<div align="center">

<img src="docs/icon/seonterm-256.png" width="128" alt="SeonTerm 아이콘">

# SeonTerm

**SSH · SFTP · FTP · S3 · RDP · VNC · 로컬 터미널을 한 화면에서 쓰는 원격 접속 앱**

MobaXterm처럼 세션을 저장해 두고 더블클릭으로 접속합니다. Windows와 macOS를 지원합니다.

[![Release](https://img.shields.io/github/v/release/minseonjae/SeonTerm?include_prereleases&label=release)](https://github.com/minseonjae/SeonTerm/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS-lightgrey)
[![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app)
[![Svelte 5](https://img.shields.io/badge/Svelte-5-FF3E00?logo=svelte&logoColor=white)](https://svelte.dev)
[![Rust](https://img.shields.io/badge/Rust-stable-000000?logo=rust&logoColor=white)](https://www.rust-lang.org)

<img src="docs/screenshots/welcome.png" width="860" alt="SeonTerm 첫 화면">

</div>

## ✨ 주요 기능

| | 기능 | 설명 |
|---|---|---|
| 🖥️ | **SSH 터미널** | 시스템 `ssh` 사용. 키 파일, 점프 호스트, tmux 자동 연결, 포트 포워딩, 저장된 비밀번호 자동 입력 |
| 📁 | **SFTP · FTP · S3** | 폴더 통째로 보내기·받기, 진행률 표시와 취소, 끌어다 놓기 업로드, 권한 변경(서버가 지원할 때). FTPS와 S3 호환 저장소(MinIO 등)도 지원 |
| 🪟 | **RDP** | 해상도·화질 옵션, 저대역폭 모드, 클립보드 공유(텍스트·**파일 복사 양방향**, 받은 파일은 다운로드 폴더에 저장), Ctrl+Alt+Del |
| 🖼️ | **VNC** | noVNC 기반 화면 보기와 클립보드 |
| 💻 | **로컬 터미널** | 기본 셸(zsh, PowerShell 등)이나 고른 셸(bash, cmd, Git Bash, WSL 등)을 탭으로 |
| 🤖 | **AI 코딩 세션** | 프로젝트 폴더를 저장해 두고 더블클릭으로 [Claude Code](https://code.claude.com/docs) 켜기. 일하는 중·답 기다림·끝남을 탭에 표시 (로컬·SSH 터미널에서 직접 켠 것도. Windows에서는 일하는 중과 멈춤만). Claude Code는 따로 설치해야 합니다 |
| 🧩 | **탭과 분할 화면** | 탭 위치 고르기(위·왼쪽·오른쪽), 탭 이름 바꾸기, 끌어서 옮기기, 열린 탭을 나눠 보기(분할 화면 버튼 오른쪽 클릭으로 보일 탭 고르기), 탭 목록 검색, 모든 탭 닫기 |
| 📡 | **동시 입력** | 여러 서버에 같은 명령을 한 번에 입력. 로그인할 때 ID와 비밀번호도 한 번만 입력, 동시 붙여넣기, 칸마다 제외 가능 |
| 🗂️ | **세션 관리** | 폴더 안 폴더, 드래그로 정렬, IP 범위로 일괄 생성, 내보내기·불러오기 |
| 📊 | **서버 모니터링** | 상태 표시줄에 CPU·메모리·디스크·네트워크 (Linux 서버) |
| 🎨 | **테마와 언어** | 다크/라이트, 한국어/영어, 단축키 변경, 창 크기 복원, 열려 있던 탭 다시 열기(설정에서 켬) |

## ⬇️ 내려받기

[Releases](https://github.com/minseonjae/SeonTerm/releases) 페이지에서 OS에 맞는 파일을 받습니다.

| OS | 파일 |
|---|---|
| macOS (Apple Silicon·Intel) | `SeonTerm_<버전>_universal.dmg` |
| Windows 10/11 | `SeonTerm_<버전>_x64-setup.exe` |

> 아직 코드 서명을 하지 않아 처음 실행할 때 경고가 뜹니다. macOS는 앱을 한 번 연 뒤 **시스템 설정 → 개인정보 보호 및 보안 → 그래도 열기**, Windows는 **추가 정보 → 실행**을 누르세요. 자세한 내용은 [3-4절](#3-4-코드-서명이-없을-때-생기는-일-현재-상태)에 있습니다.

> 빌드 결과물 정리와 앱 데이터 위치는 [docs/BUILD_AND_CLEAN.md](docs/BUILD_AND_CLEAN.md)에 있습니다.

---

# 🛠️ 직접 빌드하기

## 1. 준비 (PC마다 한 번)

| OS | 설치할 것 |
|---|---|
| Windows | [Node.js LTS](https://nodejs.org), [Rust](https://rustup.rs) (stable-msvc), Visual Studio 2022 Build Tools("C++를 사용한 데스크톱 개발" 선택). WebView2는 Windows 10/11에 기본으로 들어 있습니다. |
| macOS | Node.js LTS, Rust (rustup), `xcode-select --install` |

설치가 끝나면 프로젝트 폴더에서 패키지를 설치합니다.

```
npm install
```

맥과 윈도우를 오가며 작업한다면 OS가 바뀔 때마다 `node_modules`를 지우고 다시 설치하세요.

## 2. 개발 실행

```
npm run tauri dev
```

- 첫 빌드는 7~10분쯤 걸리고, 그다음부터는 수 초에서 수십 초입니다.
- 화면 코드(`src/`)는 저장하면 바로 반영됩니다.
- Rust 코드(`src-tauri/src/`)는 저장하면 다시 빌드된 뒤 앱이 재시작됩니다.

검사 명령:

```
npm run check                 # 화면 코드 타입 검사
cd src-tauri && cargo check   # Rust 검사 (앱을 끈 상태에서)
```

---

## 3. 배포 (설치 파일 만들기)

### 3-1. 배포 전 체크리스트

1. **버전 올리기**: 아래 다섯 파일의 버전을 같은 값으로 맞춥니다. 설치 파일에 표시되는 버전은 `tauri.conf.json` 값입니다.
   - `src-tauri/tauri.conf.json` → `"version"`
   - `src-tauri/Cargo.toml` → `version`
   - `src-tauri/Cargo.lock` → `name = "seonterm"` 항목의 `version`
   - `package.json` → `"version"`
   - `package-lock.json` → 맨 위와 `packages`의 `""` 항목, 두 곳의 `"version"`

   > Windows MSI는 `1.2.3` 같은 숫자 형식만 받습니다. `1.2.3-beta` 같은 꼬리표는 쓸 수 없습니다.
2. **라이선스 고지 갱신**: 라이브러리를 추가하거나 바꿨다면 아래 명령을 실행합니다. 그러면 `THIRD_PARTY_NOTICES.txt`가 다시 만들어지고, 설치 파일에 자동으로 들어갑니다.
   ```
   npm run notices
   ```
3. **검사**: `npm run check`과 `cargo check`이 경고 없이 끝나야 합니다.
4. **실제 서버 확인**: SSH, SFTP, FTP, S3, RDP, VNC에 각각 한 번씩 접속해 봅니다.

### 3-2. Windows

```
npm run tauri build
```

결과물은 `src-tauri\target\release\bundle\` 아래에 생깁니다.

| 파일 | 용도 |
|---|---|
| `nsis\SeonTerm_<버전>_x64-setup.exe` | 일반 설치 파일 (**배포용 추천**) |
| `msi\SeonTerm_<버전>_x64_en-US.msi` | 회사 PC 일괄 배포(그룹 정책, SCCM 등)용 |
| `src-tauri\target\release\seonterm.exe` (`bundle\` 폴더 밖) | 설치 없이 실행하는 파일. WebView2가 있는 PC에서만 동작합니다. |

- 첫 배포 빌드는 오래 걸립니다(최적화 설정 때문). 노트북에서는 전원을 연결한 상태로 진행하세요.
- 처음 빌드할 때 Tauri가 설치 파일 제작 도구(WiX, NSIS)를 자동으로 내려받습니다. 인터넷 연결이 필요합니다.

### 3-3. macOS

맥에서 실행합니다. Windows에서는 맥용 파일을 만들 수 없습니다.

```
npm run tauri build
```

| 파일 | 용도 |
|---|---|
| `bundle/macos/SeonTerm.app` | 앱 본체 |
| `bundle/dmg/SeonTerm_<버전>_<arch>.dmg` | 배포용 디스크 이미지 |

Apple Silicon(M1 이상)과 Intel 맥에서 모두 돌아가는 파일이 필요하면 유니버설 빌드를 합니다.

```
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npm run tauri build -- --target universal-apple-darwin
```

### 3-4. 코드 서명이 없을 때 생기는 일 (현재 상태)

아직 코드 서명을 하지 않았습니다. 그래서 받는 사람에게 경고가 뜹니다.

| OS | 증상 | 받는 사람이 할 일 |
|---|---|---|
| Windows | "Windows의 PC 보호" 파란 창 (SmartScreen) | **추가 정보 → 실행** |
| macOS | "확인되지 않은 개발자" 또는 "손상되었기 때문에 열 수 없습니다" | **macOS 15 이상**: 앱을 한 번 열어 경고를 닫은 뒤, **시스템 설정 → 개인정보 보호 및 보안**을 아래로 내려 **그래도 열기**를 누릅니다(앱을 연 뒤 한 시간쯤 보임).<br>**macOS 14 이하**: 앱을 우클릭한 뒤 **열기**를 누릅니다.<br>그래도 안 되면 터미널에서 `xattr -cr /Applications/SeonTerm.app`을 실행합니다. |

경고를 없애려면 아래 인증서가 필요합니다. 도입 여부는 아직 정하지 않았습니다.
- Windows: 코드 서명 인증서 (연 수십만 원 수준)
- macOS: Apple Developer 계정 (연 $99)과 공증(notarization)

### 3-5. 배포할 때 같이 알려줄 것

- 저장된 세션과 설정은 아래 위치에 있습니다. 앱을 다시 설치하거나 업데이트해도 그대로 남습니다.
  - Windows: `%APPDATA%\seonterm\`
  - macOS: `~/Library/Application Support/seonterm/`
- **세션 파일에는 비밀번호가 암호화되지 않은 상태로 저장됩니다.** 세션을 다른 사람에게 넘길 때는 사이드바 ⋮ 메뉴의 **세션 내보내기**를 쓰세요. **세션 내보내기 (비밀번호 포함)** 으로 만든 파일에는 비밀번호가 그대로 들어 있습니다.
- 오픈소스 라이선스 고지는 설정 → 정보 → **오픈소스 라이선스** 버튼에서 볼 수 있습니다.

---

## 4. 기술 구성

| 영역 | 사용 기술 |
|---|---|
| 앱 틀 | Tauri 2 (Rust) |
| 화면 | Svelte 5, Vite 8, TypeScript 6 |
| 터미널 | xterm.js 6 (WebGL), portable-pty, 시스템 `ssh` |
| SFTP와 모니터링 | russh, russh-sftp |
| FTP/FTPS | suppaftp |
| S3 | reqwest |
| RDP | IronRDP |
| VNC | noVNC |

## 5. 라이선스

SeonTerm은 [MIT 라이선스](LICENSE)로 배포합니다.
함께 쓰는 오픈소스의 라이선스 고지는 [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt)에 있습니다.
