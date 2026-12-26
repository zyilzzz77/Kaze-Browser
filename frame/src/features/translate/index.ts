export { translate } from "./lib/translate.svelte";
export { translateMenu } from "./lib/menu.svelte";
export { default as TranslateButton } from "./components/TranslateButton.svelte";
export const loadTranslatePanel = () => import("./components/TranslatePanel.svelte");
export const loadSelectionPanel = () => import("./components/SelectionPanel.svelte");
