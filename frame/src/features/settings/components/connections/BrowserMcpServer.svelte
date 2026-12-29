<script lang="ts">
  import { onMount } from "svelte";
  import { browserMcp } from "$domain/browser-mcp";
  import { preferences } from "$domain/preferences";
  import * as m from "$shared/i18n/messages";
  import Badge from "$shared/ui/Badge";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import SettingsRow from "$shared/ui/SettingsRow";
  import type { BrowserMcpSetup as Setup } from "$shared/ipc/bindings";
  import PreferenceSwitch from "../PreferenceSwitch.svelte";
  import BrowserMcpAddress from "./BrowserMcpAddress.svelte";
  import BrowserMcpApps from "./BrowserMcpApps.svelte";
  import BrowserMcpPort from "./BrowserMcpPort.svelte";
  import BrowserMcpSetup from "./BrowserMcpSetup.svelte";
  import BrowserMcpSites from "./BrowserMcpSites.svelte";
  import BrowserMcpSkills from "./BrowserMcpSkills.svelte";
  import BrowserMcpSpace from "./BrowserMcpSpace.svelte";
  import BrowserMcpToken from "./BrowserMcpToken.svelte";

  /** The browser's own MCP server: who may use it, where it listens and how an
   *  agent is set up. It mounts once; what native reports only changes text. */
  onMount(() => browserMcp.watch());

  const CLOCK_MS = 60_000;
  let now = $state(Date.now());
  onMount(() => {
    const timer = setInterval(() => (now = Date.now()), CLOCK_MS);
    return () => clearInterval(timer);
  });
  // News is told by the time it came in, not by the clock's last turn.
  $effect(() => {
    void browserMcp.status();
    now = Date.now();
  });

  let enabled = $derived(preferences.value("mcp.enabled") === "true");
  let status = $derived(browserMcp.status());
  let port = $derived(status?.port ?? preferences.value("mcp.port"));
  let names = $derived([...new Set(browserMcp.clients().map((client) => client.name))]);

  let setup = $state.raw<Setup | null>(null);
  let unread = $state(false);
  // The address follows the port; the one shown stays until the new one is in.
  $effect(() => {
    void port;
    let current = true;
    void browserMcp.setup().then((next) => {
      if (!current) return;
      unread = next === null;
      if (next) setup = next;
    });
    return () => (current = false);
  });

  type Told = { tone: "neutral" | "success" | "danger"; state: string; help: string };
  let told = $derived.by((): Told => {
    if (browserMcp.failed())
      return { tone: "danger", state: m.mcp_state_unread(), help: m.mcp_state_unread_help() };
    if (!status) return { tone: "neutral", state: m.mcp_state_reading(), help: "" };
    if (!status.available)
      return { tone: "danger", state: m.mcp_state_failed(), help: m.mcp_not_here() };
    switch (status.state) {
      case "off":
        return { tone: "neutral", state: m.mcp_state_off(), help: m.mcp_state_off_help() };
      case "starting":
        return { tone: "neutral", state: m.mcp_state_starting(), help: "" };
      case "listening":
        return {
          tone: "success",
          state: m.mcp_state_running(),
          help: names.length
            ? m.mcp_state_connected({ agents: names.join(", ") })
            : m.mcp_state_running_help({ port }),
        };
      case "failed":
        return {
          tone: "danger",
          state: m.mcp_state_failed(),
          help:
            status.problem === "port_in_use"
              ? m.mcp_problem_port({ port })
              : status.problem === "token_unreadable"
                ? m.mcp_problem_token()
                : m.mcp_problem_unavailable(),
        };
    }
  });
</script>

<SettingsGroup title={m.mcp_group()}>
  <PreferenceSwitch
    id="mcp.enabled"
    preference="mcp.enabled"
    disabled={status?.available === false && !enabled}
  />
  <SettingsRow title={m.mcp_state()} description={told.help}>
    <span role="status">
      <Badge tone={told.tone} dot={told.tone !== "neutral"}>{told.state}</Badge>
      <span class="sr-only">{told.help}</span>
    </span>
  </SettingsRow>
</SettingsGroup>
<BrowserMcpApps {enabled} {now} />
<BrowserMcpSkills />
<BrowserMcpAddress {enabled} url={setup?.url ?? null} {now} />
<SettingsGroup title={m.mcp_server_group()}>
  <PreferenceSwitch id="mcp.auto-start" preference="mcp.auto-start" />
  <BrowserMcpPort />
  <BrowserMcpToken {enabled} />
  <BrowserMcpSpace />
  <PreferenceSwitch id="mcp.confirm-actions" preference="mcp.confirm-actions" />
  <PreferenceSwitch id="mcp.allow-js" preference="mcp.allow-js" />
  <PreferenceSwitch id="mcp.devtools" preference="mcp.devtools" />
  <BrowserMcpSites />
  <BrowserMcpSetup {enabled} {setup} {unread} />
</SettingsGroup>
