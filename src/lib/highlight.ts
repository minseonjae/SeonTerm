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

/** 프로그램이 켜 둔 글자 모양. 글자색·배경색·속성(굵게, 밑줄 등)을 따로 기억한다
 *  (글자색만 되돌린 ESC[39m 뒤에도 굵게·배경이 남아 있으면 강조하지 않아야 한다: 강조 끝의 22가 원래 굵게를 끈다) */
interface SgrState {
  fg: boolean;
  bg: boolean;
  /** 켜져 있는 속성 번호(1~9, 윗줄은 10)의 비트 */
  attrs: number;
}

/** 속성을 끄는 코드 → 끄는 속성 번호들 */
const ATTR_OFF: Record<number, number[]> = { 22: [1, 2], 23: [3], 24: [4], 25: [5, 6], 27: [7], 28: [8], 29: [9], 55: [10] };

/** SGR(ESC [ … m)을 읽어 상태를 고친다 */
function applySgr(seq: string, st: SgrState): void {
  const m = seq.match(/^\x1b\[([0-9;:]*)m$/);
  if (!m) return;
  const params = m[1] === '' ? ['0'] : m[1].split(';');
  for (let i = 0; i < params.length; i++) {
    // "38:2::r:g:b", "4:3"처럼 ':'로 이은 값은 한 덩어리 (첫 값이 코드)
    const sub = params[i].split(':');
    const p = Number(sub[0] || 0);
    if (p === 0) {
      st.fg = st.bg = false;
      st.attrs = 0;
    } else if (p === 38 || p === 48 || p === 58) {
      if (p === 38) st.fg = true;
      else if (p === 48) st.bg = true;
      // ';'로 이은 256색(38;5;n)·트루컬러(38;2;r;g;b) 인자 건너뛰기. 58(밑줄 색)은 글자 모양에 넣지 않는다
      if (sub.length === 1) i += params[i + 1] === '5' ? 2 : 4;
    } else if (p === 39) st.fg = false;
    else if (p === 49) st.bg = false;
    else if ((p >= 30 && p <= 37) || (p >= 90 && p <= 97)) st.fg = true;
    else if ((p >= 40 && p <= 47) || (p >= 100 && p <= 107)) st.bg = true;
    else if (p === 4 && sub[1] === '0') st.attrs &= ~(1 << 4); // 4:0 = 밑줄 끔
    else if (p >= 1 && p <= 9) st.attrs |= 1 << p;
    else if (p === 21) st.attrs |= 1 << 4; // 이중 밑줄
    else if (p === 53) st.attrs |= 1 << 10; // 윗줄
    else if (ATTR_OFF[p]) for (const a of ATTR_OFF[p]) st.attrs &= ~(1 << a);
  }
}

/** 터미널마다 하나씩 만든다 (조각 사이의 색 상태와 잘린 시퀀스를 기억) */
export function createHighlighter(): (chunk: string) => string {
  let carry = '';
  const st: SgrState = { fg: false, bg: false, attrs: 0 };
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
          applySgr(part, st);
          return part;
        }
        // 색·배경·속성이 하나라도 켜져 있는 구간은 건드리지 않는다
        return st.fg || st.bg || st.attrs || !/[A-Za-z]/.test(part) ? part : paint(part);
      })
      .join('');
  };
}
