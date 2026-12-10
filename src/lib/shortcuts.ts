// 단축키 정의와 매칭. 사용자가 설정에서 바꾼 값(settings.shortcuts)이 기본값보다 우선한다.
// macOS에서는 Ctrl 대신 Cmd(⌘)로도 동작한다.

export type ActionId =
  | 'newSession'
  | 'closeTab'
  | 'localShell'
  | 'nextTab'
  | 'prevTab'
  | 'find'
  | 'zoomIn'
  | 'zoomOut'
  | 'zoomReset'
  | 'toggleMulti'
  | 'multiPaste'
  | 'settings';

/** 기본 단축키 — 터미널 프로그램(bash 등)의 Ctrl+W·Ctrl+N 등과 겹치지 않게 Ctrl+Shift 위주 */
export const DEFAULT_SHORTCUTS: Record<ActionId, string> = {
  newSession: 'Ctrl+Shift+N',
  closeTab: 'Ctrl+Shift+W',
  localShell: 'Ctrl+Shift+T',
  nextTab: 'Ctrl+Tab',
  prevTab: 'Ctrl+Shift+Tab',
  find: 'Ctrl+Shift+F',
  zoomIn: 'Ctrl+=',
  zoomOut: 'Ctrl+-',
  zoomReset: 'Ctrl+0',
  toggleMulti: 'Ctrl+Shift+B',
  multiPaste: 'Ctrl+Shift+M',
  settings: 'Ctrl+,',
};

export const ACTION_IDS = Object.keys(DEFAULT_SHORTCUTS) as ActionId[];

/** 키 이벤트 → "Ctrl+Shift+N" 형식 문자열 (수정키만 눌렸으면 null) */
export function comboFromEvent(e: KeyboardEvent): string | null {
  if (['Control', 'Shift', 'Alt', 'Meta'].includes(e.key)) return null;
  const parts: string[] = [];
  if (e.ctrlKey || e.metaKey) parts.push('Ctrl');
  if (e.altKey) parts.push('Alt');
  if (e.shiftKey) parts.push('Shift');
  parts.push(keyName(e));
  return parts.join('+');
}

/** 자판 배열·Shift 영향을 줄이기 위해 가능한 한 물리 키(code) 기준 이름을 쓴다 */
function keyName(e: KeyboardEvent): string {
  const c = e.code;
  if (c.startsWith('Key')) return c.slice(3); // KeyN → N
  if (c.startsWith('Digit')) return c.slice(5); // Digit0 → 0
  const map: Record<string, string> = {
    Equal: '=',
    Minus: '-',
    Comma: ',',
    Period: '.',
    Slash: '/',
    Backquote: '`',
    BracketLeft: '[',
    BracketRight: ']',
    Semicolon: ';',
    Quote: "'",
    Backslash: '\\',
    NumpadAdd: '=',
    NumpadSubtract: '-',
  };
  return map[c] ?? (e.key.length === 1 ? e.key.toUpperCase() : e.key);
}

function normalize(combo: string): string {
  const parts = combo.split('+').map((p) => p.trim()).filter(Boolean);
  const key = parts.pop() ?? '';
  const mods = new Set(parts.map((p) => (/^(cmd|meta|command|⌘)$/i.test(p) ? 'Ctrl' : p[0].toUpperCase() + p.slice(1).toLowerCase())));
  const order = ['Ctrl', 'Alt', 'Shift'].filter((m) => mods.has(m));
  return [...order, key.length === 1 ? key.toUpperCase() : key].join('+');
}

/** 현재 적용되는 단축키 표 */
export function effectiveShortcuts(custom: Record<string, string> | undefined): Record<ActionId, string> {
  const out = { ...DEFAULT_SHORTCUTS };
  for (const id of ACTION_IDS) {
    const v = custom?.[id];
    if (v && v.trim()) out[id] = v.trim();
  }
  return out;
}

/** macOS 여부 (단축키 표시를 ⌘로) */
export const IS_MAC = typeof navigator !== 'undefined' && /Mac/i.test(navigator.userAgent);

/** 화면 표시용 단축키 이름 (macOS는 Ctrl 대신 ⌘) */
export function shortcutLabel(id: ActionId, custom: Record<string, string> | undefined): string {
  const combo = effectiveShortcuts(custom)[id];
  // ⌘+Tab은 macOS 앱 전환이라 Ctrl 그대로 보여 준다
  return IS_MAC && !/\+Tab$/.test(combo) ? combo.replace(/\bCtrl\b/g, '⌘') : combo;
}

/** 이벤트에 해당하는 동작 (없으면 null) */
export function matchAction(e: KeyboardEvent, custom: Record<string, string> | undefined): ActionId | null {
  const combo = comboFromEvent(e);
  if (!combo) return null;
  const pressed = normalize(combo);
  const table = effectiveShortcuts(custom);
  for (const id of ACTION_IDS) if (normalize(table[id]) === pressed) return id;
  return null;
}

/** 같은 단축키가 두 동작에 걸려 있는지 */
export function conflicts(table: Record<ActionId, string>): Set<ActionId> {
  const seen = new Map<string, ActionId>();
  const bad = new Set<ActionId>();
  for (const id of ACTION_IDS) {
    const k = normalize(table[id]);
    if (seen.has(k)) {
      bad.add(id);
      bad.add(seen.get(k)!);
    } else seen.set(k, id);
  }
  return bad;
}
