// 시스템 ssh가 찍는 서버 신원 확인의 글을 알아본다.
//
// Windows(ConPTY)는 칸 너비에 맞춰 줄을 나눠 보내므로, 이스케이프 시퀀스와 빈칸·줄바꿈을 모두 뺀 글에서 찾는다.
// 서버의 배너로 똑같은 글을 흉내 낼 수 있다. 그래서 여기서 알아낸 것은 신호로만 쓰고, 바꾸는 것은 Rust(host_key.rs)가 직접 받은 키로 정한다

/** ssh가 "키가 바뀌었다"며 접속을 멈춘 것 */
export interface ChangedKey {
  /** 'ED25519', 'RSA', 'ECDSA' */
  algo: string;
  /** 지금 서버가 내민 키의 지문 ('SHA256:…') */
  fp: string;
  /** known_hosts에 적힌 이름. 확인을 끈 설정(StrictHostKeyChecking=no)이면 빈 문자열 */
  name: string;
}

/** 이스케이프 시퀀스: 색·커서(CSI), 창 제목 등 문자열(OSC·DCS…), 문자 집합, 그 밖의 두 글자짜리(ESC = 등) */
export const ESCAPES = /\x1b\[[0-?]*[ -/]*[@-~]|\x1b[\]P_^X][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]+[0-~]|\x1b[0-~]/g;
const squeeze = (s: string) => s.replace(ESCAPES, '').replace(/[\s\x00-\x1f]+/g, '');

export function changedKey(output: string): ChangedKey | null {
  const s = squeeze(output);
  const at = s.lastIndexOf('REMOTEHOSTIDENTIFICATIONHASCHANGED!');
  if (at < 0) return null;
  const text = s.slice(at);
  const key = text.match(/Thefingerprintforthe([A-Z0-9-]+)keysentbytheremotehostis(SHA256:[A-Za-z0-9+/]{43})\.Pleasecontactyoursystemadministrator\./);
  if (!key) return null;
  const rest = text.slice(key.index! + key[0].length);
  // DNS에 적힌 지문(SSHFP)과 다르다는 글에는 이 줄이 없다. known_hosts를 고쳐서 될 일이 아니다
  if (!/Offending[A-Z0-9-]+keyin/.test(rest)) return null;
  // 8.1까지는 "ED25519 host key for …", 그 뒤로는 "Host key for …"
  const name = rest.match(/ostkeyfor(\S{1,200}?)haschangedandyouhaverequestedstrictchecking\./);
  return { algo: key[1], fp: key[2], name: name?.[1] ?? '' };
}

/** 탭 안에서 다시 접속하며 확인할 때: ssh가 그 서버(name)를 묻고 있으면 지문이 확인받은 것과 같은지. 다른 서버(점프 등)를 묻거나 묻는 중이 아니면 null.
 *  지문으로 답할 수 있는 물음(OpenSSH 8.0부터)일 때만 'same'이다. 예전 것은 사용자가 직접 답한다 */
export function asksFor(output: string, name: string, fp: string): 'same' | 'other' | null {
  const s = squeeze(output);
  const q = s.slice(s.lastIndexOf('Theauthenticityofhost'));
  if (!q.startsWith(`Theauthenticityofhost'${name}(`) || !/\(yes\/no(?:\/\[fingerprint\])?\)\?$/.test(q)) return null;
  if (!q.includes(`keyfingerprintis${fp}.`)) return 'other';
  return q.endsWith('(yes/no/[fingerprint])?') ? 'same' : null;
}
