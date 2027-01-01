// 앱 테마(다크/라이트/시스템)와 터미널 색 구성
import type { ITheme } from '@xterm/xterm';
import { MediaQuery } from 'svelte/reactivity';

export type ResolvedTheme = 'dark' | 'light';

const osLight = new MediaQuery('(prefers-color-scheme: light)');

/** 설정값('dark'|'light'|'system') → 실제 적용할 테마. $effect·$derived에서 부르면 OS 설정이 바뀔 때 다시 계산된다 */
export function resolveTheme(setting: string): ResolvedTheme {
  if (setting === 'light' || setting === 'dark') return setting;
  return osLight.current ? 'light' : 'dark';
}

export const TERMINAL_THEMES: Record<ResolvedTheme, ITheme> = {
  dark: {
    background: '#101016',
    foreground: '#dcdce4',
    cursor: '#7c7cf0',
    cursorAccent: '#101016',
    selectionBackground: 'rgba(124, 124, 240, 0.35)',
    black: '#1e1e2a',
    red: '#f87171',
    green: '#4ade80',
    yellow: '#fbbf24',
    blue: '#60a5fa',
    magenta: '#c084fc',
    cyan: '#22d3ee',
    white: '#dcdce4',
    brightBlack: '#5a5a72',
    brightRed: '#fca5a5',
    brightGreen: '#86efac',
    brightYellow: '#fde68a',
    brightBlue: '#93c5fd',
    brightMagenta: '#d8b4fe',
    brightCyan: '#67e8f9',
    brightWhite: '#ffffff',
  },
  light: {
    background: '#fbfbfd',
    foreground: '#24242e',
    cursor: '#5b5bd6',
    cursorAccent: '#fbfbfd',
    selectionBackground: 'rgba(91, 91, 214, 0.25)',
    black: '#24242e',
    red: '#c62828',
    green: '#2e7d32',
    yellow: '#9a6700',
    blue: '#1f5fbf',
    magenta: '#8e24aa',
    cyan: '#00838f',
    white: '#c8c8d2',
    brightBlack: '#6b6b7b',
    brightRed: '#e53935',
    brightGreen: '#43a047',
    brightYellow: '#b07d00',
    brightBlue: '#3b7be0',
    brightMagenta: '#ab47bc',
    brightCyan: '#0097a7',
    brightWhite: '#ffffff',
  },
};

/** 글자와 바탕의 최소 명암비 (1이면 색을 바꾸지 않는다). 밝은 바탕에서는 흰색 글자(PowerShell에서 명령 뒤에 친 글자 등)가 묻히므로 잘 보일 만큼 진하게 그린다 */
export const TERMINAL_CONTRAST: Record<ResolvedTheme, number> = { dark: 1, light: 4.5 };
