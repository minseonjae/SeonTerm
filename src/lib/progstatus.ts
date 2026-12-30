// 터미널 안의 프로그램이 스스로 알리는 상태 (OSC 7501, Program Status Protocol 0.4판)
// https://www.superlogical.com/rex/docs/build/program-status
//
// Claude Code 등은 켜질 때 "ESC ] 7501 ; ? ST"로 묻고, 터미널이 답하면 그 뒤로 일하는 중·답을 기다림·끝남을 알린다.
// Codex(0.163부터)는 묻지 않고 바로 알리고, 제목에도 같은 것(점자로 도는 기호)을 함께 보인다.
// 사용자가 도구의 설정을 바꿀 필요가 없고, 화면 글자를 짐작하지 않아도 된다. 출력에 섞여 오므로 SSH로 접속한 서버에서 켠 것도 된다
// (tmux 안에서는 tmux가 버린다).
//
// Windows의 기본 콘솔(ConPTY)은 터미널의 답을 프로그램에 전하지 않는다. 답을 못 받은 Claude Code는 대신 제목 앞에 기호를 붙이므로
// 그것으로 일하는 중인지 멈췄는지만 안다 (applyTitle). 프로그램이 내보내는 것은 전하므로 Codex는 Windows에서도 모두 보인다.

/** 탭에 보일 상태: 일하는 중 / 내 답을 기다림 / 끝남(아직 안 봄) / 실패(아직 안 봄) / 멈춤(끝났는지 기다리는지 모름, 아직 안 봄) */
export type Activity = 'working' | 'blocked' | 'done' | 'error' | 'stopped';

/** 물음에 대한 답. 받은 글을 돌려주지 않고 늘 이 글만 보낸다 */
export const STATUS_REPLY = '\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\';
/** 물음은 `?` 하나뿐이다. `?:…`는 터미널의 답이라, 여기에도 답하면 받은 글을 그대로 되돌려 주는 장비와 끝없이 주고받는다 */
export const isStatusQuery = (data: string) => data.trim() === '?';

/** 여럿이면(도구가 하위 작업을 따로 알리기도 한다) 앞의 것을 보여 준다 */
const RANK: readonly Activity[] = ['blocked', 'working', 'error', 'stopped', 'done'];
/** 제목으로 안 상태를 적는 자리 (규격의 id로는 쓸 수 없는 글) */
const TITLE = '제목';
const MAX_RECORDS = 256;
const ID = /^[A-Za-z0-9_.+-]{1,32}(?:\/[A-Za-z0-9_.+-]{1,32}){0,7}$/;

/** 터미널 하나가 받은 상태들. id가 없는 것이 뿌리이고, "a/b"는 "a"의 아래다 */
export class ProgramStatus {
  private records = new Map<string, Activity | 'idle'>();
  /** 프로그램이 상태를 직접 알리고 있다 → 제목은 보지 않는다. 제목만으로는 끝났는지 기다리는지 몰라서 "멈춤"이 "끝남"을 가린다 */
  private told = false;

  /** "7501;" 뒤의 글을 적용한다. 규격에 맞지 않으면 버린다 (어떤 서버의 출력에도 들어 있을 수 있는 글이다) */
  apply(data: string) {
    if (data.length > 4096) return;
    const keys = new Map<string, string>();
    for (const pair of data.split(':')) {
      const m = pair.match(/^\s*([a-z]+)\s*=(.*)$/s);
      if (!m) continue;
      const value = m[2].trim();
      if (/^[A-Za-z0-9_.,+/=-]*$/.test(value)) keys.set(m[1], value);
      else if (m[1] === 'id') return; // 틀린 id를 빼고 읽으면 다른 기록(뿌리)이 바뀐다
    }
    if (keys.has('id') && !ID.test(keys.get('id')!)) return;
    const id = keys.get('id') ?? '';
    const state = keys.get('state');
    if (state === 'clear') {
      if (!id) this.told = false;
      for (const k of [...this.records.keys()]) if (!id || k === id || k.startsWith(id + '/')) this.records.delete(k);
    } else if (state === 'idle' || (state !== 'stopped' && RANK.includes(state as Activity))) {
      // app=seonterm은 이 앱이 도구를 켜기 앞에 남기는 표시다 (Rust ai.rs). 그 뒤에 켜지는 도구가 제목만 쓸 수도 있다
      if (keys.get('app') !== 'seonterm') {
        this.told = true;
        this.records.delete(TITLE);
      }
      this.records.delete(id); // 다시 넣어 가장 최근 것이 되게
      this.records.set(id, state as Activity | 'idle');
      if (this.records.size > MAX_RECORDS) this.records.delete(this.records.keys().next().value!);
    }
  }

  /** 창 제목이 바뀌었다. 일하는 동안에는 도는 기호(◐◑, 점자)로 시작하고, 멈추면 다른 글(✳ …)이 된다 */
  applyTitle(title: string) {
    if (this.told) return;
    if (/^[◐-◓⠁-⣿]/.test(title)) this.records.set(TITLE, 'working');
    else if (!title) this.records.delete(TITLE);
    else if (this.records.get(TITLE) === 'working') this.records.set(TITLE, 'stopped');
  }

  /** 프로그램이 끝났다 (셸 프롬프트가 다시 나옴, 접속이 끊김): 하던 일만 지운다. 끝남과 실패는 볼 때까지 남긴다 */
  ended() {
    this.told = false;
    for (const [k, v] of this.records) if (v === 'working' || v === 'blocked') this.records.delete(k);
  }

  /** 사용자가 그 화면을 봤다: 끝남과 실패, 멈춤을 지운다 */
  seen() {
    for (const [k, v] of this.records) if (v === 'done' || v === 'error' || v === 'stopped') this.records.delete(k);
  }

  clear() {
    this.told = false;
    this.records.clear();
  }

  get activity(): Activity | undefined {
    const all = new Set(this.records.values());
    return RANK.find((a) => all.has(a));
  }
}
