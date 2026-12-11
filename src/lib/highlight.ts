// 터미널 출력 키워드 강조 (설정에서 켰을 때만)
// 이스케이프 시퀀스(색·커서 이동 등)는 건드리지 않고, 프로그램이 색을 입히지 않은 일반 글자에만 색을 입힌다.
// (색이 있는 구간에 넣으면 키워드 뒤의 색 초기화 코드가 원래 색까지 지워 버림)

// CSI(ESC [ ...), OSC(ESC ] ... BEL/ST), 문자 집합 선택(ESC ( B 등), 기타 2바이트 ESC 시퀀스
const ESCAPES = /(\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()*+#%][ -~]|\x1b[0-~])/;

// 조각 끝에서 아직 끝나지 않은 시퀀스 (다음 조각과 이어 붙여야 함)
const UNFINISHED = /\x1b(?:\[[0-?]*[ -/]*|\][^\x07\x1b]*\x1b?|[()*+#%])?$/;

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

/** SGR(ESC [ … m)을 읽고 지금 색·굵기가 켜져 있는지 돌려준다 */
function applySgr(seq: string, colored: boolean): boolean {
  const m = seq.match(/^\x1b\[([0-9;:]*)m$/);
  if (!m) return colored;
  const params = m[1] === '' ? ['0'] : m[1].split(/[;:]/);
  for (let i = 0; i < params.length; i++) {
    const p = Number(params[i] || 0);
    if (p === 0 || p === 39) colored = false;
    else if (p === 38 || p === 48) {
      colored = true;
      i += params[i + 1] === '5' ? 2 : 4; // 256색·트루컬러 인자 건너뛰기
    } else if ((p >= 1 && p <= 9) || (p >= 30 && p <= 37) || (p >= 40 && p <= 47) || (p >= 90 && p <= 107)) colored = true;
  }
  return colored;
}

/** 터미널마다 하나씩 만든다 (조각 사이의 색 상태와 잘린 시퀀스를 기억) */
export function createHighlighter(): (chunk: string) => string {
  let carry = '';
  let colored = false;
  return (chunk: string) => {
    let text = carry + chunk;
    carry = '';
    const tail = text.match(UNFINISHED);
    if (tail && tail[0].length < 512) {
      carry = tail[0];
      text = text.slice(0, text.length - carry.length);
    }
    return text
      .split(ESCAPES)
      .map((part, i) => {
        if (i % 2 === 1) {
          colored = applySgr(part, colored);
          return part;
        }
        return colored || !/[A-Za-z]/.test(part) ? part : paint(part);
      })
      .join('');
  };
}
