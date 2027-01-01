// SSH 포트 포워딩(-L / -R / -D) 검사와 ssh 인자 만들기
import type { PortForward } from './types';

/** 포워딩 값이 어긋난 이유 (i18n 키와 짝) */
export type ForwardError = 'port' | 'dest' | 'value';

/** IPv6 주소인지 (앞뒤 [ ]는 떼고 넘긴다). 범위 표시(%eth0)도 허용 */
function isIpv6(v: string): boolean {
  return /^[0-9A-Fa-f:.]+(%[A-Za-z0-9._-]+)?$/.test(v) && (v.match(/:/g)?.length ?? 0) >= 2;
}

/** 앞뒤 공백과 IPv6를 감싼 [ ]를 뗀다 */
export function cleanHost(v: string): string {
  const s = v.trim();
  return /^\[.*\]$/.test(s) ? s.slice(1, -1) : s;
}

/** 점프 호스트 한 칸 "[사용자@]주소[:포트]"을 나눈다 (포트가 붙은 IPv6 주소는 [ ]로 감싼다) */
export function parseHop(v: string): { user: string; host: string; port: number } {
  const at = v.lastIndexOf('@');
  const hp = v.slice(at + 1).trim();
  const m = hp.match(/^\[(.+)\](?::(\d+))?$|^([^:]+)(?::(\d+))?$/);
  return { user: v.slice(0, Math.max(at, 0)).trim(), host: m?.[1] ?? m?.[3] ?? hp, port: Number(m?.[2] ?? m?.[4] ?? 22) };
}

/** 호스트·바인드 주소 검사: '-'로 시작하거나 공백이 있으면 안 되고, ':'는 IPv6 주소에서만 쓸 수 있다.
 *  ssh 인자 안에서 다른 뜻으로 읽힐 수 있는 글자는 받지 않는다. 바인드 주소는 '*'(모든 주소)도 허용한다. */
function hostOk(v: string, isBind: boolean): boolean {
  if (v === '') return isBind;
  if (v.startsWith('-') || /\s/.test(v)) return false;
  if (isBind && v === '*') return true;
  if (v.includes(':')) return isIpv6(v);
  return /^[A-Za-z0-9._-]+$/.test(v);
}

/** 접속 대상 호스트 검사 (앞뒤 [ ]는 cleanHost로 뗀 뒤 넘긴다): 영문·숫자·._- 또는 IPv6 주소만.
 *  ssh가 ProxyCommand(-J, ~/.ssh/config)의 %h에 넣어 로컬 셸로 실행하므로 셸 특수문자를 막는다 */
export function isSafeHost(v: string): boolean {
  return hostOk(v, false);
}

/** 사용자 이름 검사: '-'로 시작하거나 공백·셸 특수문자·제어문자가 있으면 안 된다 (ProxyCommand의 %r 대비).
 *  Windows 도메인 계정(DOMAIN\user)을 위해 \는 허용하되 OpenSSH처럼 마지막 글자로는 받지 않는다 */
export function isSafeUser(v: string): boolean {
  return v !== '' && !v.startsWith('-') && !v.endsWith('\\') && !/['"`$;&|<>(){}%\s\x00-\x1f\x7f]/.test(v);
}

/** 저장된 포워딩 중 쓸 수 있는 것만 (주소를 다듬은 뒤 검사). ssh 인자와 상태 표시줄이 같은 목록을 쓴다 */
export function validForwards(list: PortForward[] | undefined): { valid: PortForward[]; skipped: number } {
  const valid: PortForward[] = [];
  let skipped = 0;
  for (const raw of list ?? []) {
    const f: PortForward = { ...raw, bind: cleanHost(raw.bind), dest_host: cleanHost(raw.dest_host) };
    if (checkForward(f)) skipped++;
    else valid.push(f);
  }
  return { valid, skipped };
}

export const portOk = (p: number) => Number.isInteger(p) && p >= 1 && p <= 65535;

/** 포워딩 하나를 검사한다 (값은 cleanHost로 다듬은 뒤 넘긴다). 문제 없으면 null */
export function checkForward(f: PortForward): ForwardError | null {
  if (f.kind !== 'L' && f.kind !== 'R' && f.kind !== 'D') return 'value';
  if (!hostOk(f.bind, true)) return 'value';
  if (!portOk(f.port)) return 'port';
  if (f.kind === 'D') return null;
  if (!f.dest_host) return 'dest';
  if (!hostOk(f.dest_host, false)) return 'value';
  if (!portOk(f.dest_port)) return 'port';
  return null;
}

/** ssh 인자 안의 주소: IPv6는 [ ]로 감싼다 */
const wrap = (h: string) => (h.includes(':') ? `[${h}]` : h);

/** ssh에 넘길 인자 두 개 (예: ['-L', '127.0.0.1:8080:db:5432']) */
export function forwardArgs(f: PortForward): string[] {
  const bind = f.bind ? `${wrap(f.bind)}:` : '';
  if (f.kind === 'D') return ['-D', `${bind}${f.port}`];
  return [`-${f.kind}`, `${bind}${f.port}:${wrap(f.dest_host)}:${f.dest_port}`];
}

/** 사람이 읽는 한 줄 (예: "L 127.0.0.1:8080 → db:5432", "D 1080 (SOCKS)") */
export function describeForward(f: PortForward): string {
  const listen = f.bind ? `${wrap(f.bind)}:${f.port}` : String(f.port);
  if (f.kind === 'D') return `D ${listen} (SOCKS)`;
  return `${f.kind} ${listen} → ${wrap(f.dest_host)}:${f.dest_port}`;
}
