<script lang="ts">
  // 권한 변경: rwx 체크박스 ↔ 8진수(755 등)
  import { t } from '../../lib/i18n';
  import Modal from '../Modal.svelte';

  let {
    name,
    permissions,
    onclose,
    onapply,
  }: { name: string; permissions: string; onclose: () => void; onapply: (mode: number) => void } = $props();

  // "drwxr-xr-x" → 0o755, "drwxrwxrwt" → 0o1777
  // 실행 자리의 s/t는 실행 권한 + 특수 비트, 대문자 S/T는 실행 권한 없이 특수 비트만
  function parse(p: string): number {
    const bits = p.slice(1, 10);
    let mode = 0;
    for (let i = 0; i < 9; i++) {
      const c = bits[i];
      if (!c || c === '-') continue;
      if (i % 3 === 2) {
        // 실행 자리: 특수 비트 (owner=setuid 4000, group=setgid 2000, others=sticky 1000)
        const special = [0o4000, 0o2000, 0o1000][(i - 2) / 3];
        if (c === 's' || c === 't') mode |= special | (1 << (8 - i));
        else if (c === 'S' || c === 'T') mode |= special;
        else mode |= 1 << (8 - i);
      } else {
        mode |= 1 << (8 - i);
      }
    }
    return mode;
  }

  // svelte-ignore state_referenced_locally
  let mode = $state(parse(permissions));
  // 특수 비트가 있으면 4자리(1777 등), 없으면 3자리(755 등)
  let octal = $derived(mode > 0o777 ? mode.toString(8).padStart(4, '0') : mode.toString(8).padStart(3, '0'));

  const who = ['owner', 'group', 'others'] as const;
  const what = ['r', 'w', 'x'] as const;

  function toggle(bit: number) {
    mode ^= bit;
  }

  // 3자리를 입력하면 특수 비트는 그대로 두고, 4자리면 특수 비트까지 바꾼다
  function setOctal(v: string) {
    // 4자리가 보이는 상태에서 한 글자를 지우는 중(3자리)에는 바꾸지 않는다 (입력 도중 값이 튀는 것 방지)
    if (/^[0-7]{3}$/.test(v) && octal.length === 3) mode = (mode & 0o7000) | parseInt(v, 8);
    else if (/^[0-7]{4}$/.test(v)) mode = parseInt(v, 8);
  }

  // 입력을 마치면(Enter·포커스 이동) 3자리 값도 반영하고, 실제 적용될 값을 다시 보여 준다
  // (4755가 보이던 칸을 755로 고쳐도 반영되지 않아 화면과 실제 값이 달라지던 문제)
  function commitOctal(el: HTMLInputElement) {
    if (/^[0-7]{3}$/.test(el.value)) mode = (mode & 0o7000) | parseInt(el.value, 8);
    el.value = octal;
  }
</script>

<Modal title={t('sftp.chmodTitle', { name })} width={360} {onclose}>
  <table>
    <thead>
      <tr><th></th>{#each what as w}<th>{t(`sftp.perm_${w}`)}</th>{/each}</tr>
    </thead>
    <tbody>
      {#each who as w, row}
        <tr>
          <td>{t(`sftp.who_${w}`)}</td>
          {#each what as _, col}
            {@const bit = 1 << (8 - (row * 3 + col))}
            <td><input type="checkbox" checked={(mode & bit) !== 0} onchange={() => toggle(bit)} /></td>
          {/each}
        </tr>
      {/each}
    </tbody>
  </table>
  <label class="oct">
    <span>{t('sftp.octal')}</span>
    <input
      value={octal}
      maxlength="4"
      oninput={(e) => setOctal((e.target as HTMLInputElement).value)}
      onchange={(e) => commitOctal(e.target as HTMLInputElement)}
      onkeydown={(e) => {
        // Enter는 Modal이 확인 버튼을 누른다. 그 전에 입력한 3자리 값을 먼저 반영한다 (change 이벤트는 keydown보다 늦다)
        if (e.key === 'Enter' && !e.isComposing) commitOctal(e.currentTarget);
      }}
    />
  </label>

  {#snippet footer()}
    <button class="btn" onclick={onclose}>{t('dlg.cancel')}</button>
    <button class="btn primary" onclick={() => onapply(mode)}>{t('ok')}</button>
  {/snippet}
</Modal>

<style>
  table {
    width: 100%;
    border-collapse: collapse;
    margin-bottom: 12px;
  }
  th,
  td {
    text-align: center;
    padding: 6px;
    color: var(--text);
  }
  th {
    font-weight: 500;
    color: var(--text-dim);
    font-size: 12px;
  }
  td:first-child {
    text-align: left;
  }
  .oct {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .oct span {
    color: var(--text-dim);
    font-size: 12px;
  }
  .oct input {
    width: 80px;
    font-family: var(--font-mono);
  }
</style>
