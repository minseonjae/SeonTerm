# SeonTerm 빌드 결과물 정리와 데이터 위치

준비·실행·빌드 방법은 [README](../README.md)의 "직접 빌드하기"에 있습니다. 모든 명령은 프로젝트 최상위 폴더에서 실행합니다.

- OS가 바뀌면 `node_modules` 폴더를 지우고 `npm install`을 다시 하세요.
- 라이브러리를 바꾼 뒤에는 `npm run notices`로 오픈소스 라이선스 고지 파일(`THIRD_PARTY_NOTICES.txt`)을 다시 만드세요.

## 1. 정리

```bash
# Rust 빌드 결과물 삭제 (용량 확보에 가장 효과적, 다음 빌드는 처음부터)
cd src-tauri && cargo clean && cd ..
```

`node_modules`, `dist` 폴더는 탐색기/Finder에서 지워도 됩니다. 지운 뒤에는 `npm install`을 다시 하세요.

## 2. 앱 데이터 위치

| 내용 | Windows | macOS |
|---|---|---|
| 세션·폴더·설정 (`sessions.json`), AI 세션 (`ai_sessions.json`), 승인한 RDP·FTPS 인증서 (`rdp_known_hosts.json`, `ftp_known_hosts.json`) | `%APPDATA%\seonterm\` | `~/Library/Application Support/seonterm/` |
| 기본 로그 폴더 | `%USERPROFILE%\seonterm-logs\` | `~/seonterm-logs/` |
| RDP 디버그 로그 | `%TEMP%\seonterm_rdp.log` | `$TMPDIR/seonterm_rdp.log` |
| RDP에서 받은 파일 | 사용자의 다운로드 폴더 | `~/Downloads/` |
