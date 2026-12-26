import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

// 대화상자·메뉴는 열릴 때의 값으로 한 번만 초기화하는 게 의도된 동작이라
// (App.svelte에서 {#key}로 매번 새로 그림) 해당 경고만 숨긴다.
const INIT_ONCE = /(SessionDialog|AiDialog|AskDialog|ContextMenu)\.svelte$/;

export default {
  preprocess: vitePreprocess(),
  compilerOptions: {
    warningFilter: (w) => !(w.code === "state_referenced_locally" && INIT_ONCE.test(w.filename ?? "")),
  },
};
