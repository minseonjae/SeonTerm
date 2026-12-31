import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  // Rust 쪽 오류가 화면에서 지워지지 않게
  clearScreen: false,
  build: {
    // noVNC(ESM)가 top-level await를 쓰므로 최신 문법 그대로 출력 (WebView2·WKWebView 모두 지원)
    target: "esnext",
  },
  server: {
    // tauri.conf.json의 devUrl과 같아야 하므로, 이 포트를 쓰고 있으면 다른 포트로 바꾸지 않고 멈춘다
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
});
