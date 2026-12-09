// 터미널 출력 키워드 강조 (설정에서 켰을 때만)
// 이스케이프 시퀀스(색·커서 이동 등)는 건드리지 않고 일반 글자 부분에만 색을 입힌다.

// CSI(ESC [ ...), OSC(ESC ] ... BEL/ST), 기타 2바이트 ESC 시퀀스
const ESCAPES = /(\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_])/;

const RULES: { re: RegExp; color: string }[] = [
  // 오류·실패 → 빨강 (굵게)
  { re: /\b(ERROR|ERRORS|FAIL|FAILED|FAILURE|FATAL|CRITICAL|DENIED|REFUSED|Traceback|error|failed|failure|fatal)\b/g, color: '1;31' },
  // 경고 → 노랑
  { re: /\b(WARN|WARNING|WARNINGS|warning|Warning)\b/g, color: '1;33' },
  // 정상 → 초록
  { re: /\b(OK|PASS|PASSED|SUCCESS|SUCCEEDED|Success|successful)\b/g, color: '1;32' },
];

function paint(text: string): string {
  for (const { re, color } of RULES) {
    text = text.replace(re, `\x1b[${color}m$1\x1b[22;39m`);
  }
  return text;
}

export function highlight(chunk: string): string {
  if (!/[A-Za-z]/.test(chunk)) return chunk;
  return chunk
    .split(ESCAPES)
    .map((part, i) => (i % 2 === 1 ? part : paint(part)))
    .join('');
}
