import { mount } from 'svelte';
import '@fontsource/jetbrains-mono/400.css';
import '@fontsource/jetbrains-mono/500.css';
import '@tabler/icons-webfont/dist/tabler-icons.min.css';
import '@xterm/xterm/css/xterm.css';
import './app.css';
import App from './App.svelte';

const app = mount(App, { target: document.getElementById('app')! });

export default app;
