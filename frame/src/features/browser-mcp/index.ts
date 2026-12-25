export { default as McpButton } from "./components/McpButton.svelte";
export { mcpMenu } from "./lib/menu.svelte";
export const loadMcpPanel = () => import("./components/McpPanel.svelte");
export const loadMcpAsks = () => import("./components/McpAsks.svelte");
