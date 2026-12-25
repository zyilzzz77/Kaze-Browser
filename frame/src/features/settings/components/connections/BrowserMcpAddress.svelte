<script lang="ts">
  import { onDestroy } from "svelte";
  import type { BrowserMcpGrant } from "$shared/ipc/bindings";
  import { browserMcp } from "$domain/browser-mcp";
  import * as m from "$shared/i18n/messages";
  import { ago } from "$shared/lib/ago";
  import { formatLocale } from "$shared/lib/format-locale";
  import Button from "$shared/ui/Button";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import SettingsRow from "$shared/ui/SettingsRow";
  import { keepingFocus } from "../../lib/keep-focus";
  import { appProblem, lastUsed, pairingOpen, pairingState } from "../../lib/mcp-apps";

  /** For an app that only takes an address. One new app at a time is let sign
   *  in; its code shows in the main window, never here. */
  let { enabled, url, now }: { enabled: boolean; url: string | null; now: number } = $props();

  const SAID_MS = 1800;

  let pairing = $derived(browserMcp.pairing());
  let open = $derived(pairingOpen(pairing));
  let busy = $state(false);
  let failed = $state(false);
  let copied = $state(false);
  let copyFailed = $state(false);
  let leaving = $state<string | null>(null);
  let problem = $state<{ id: string; text: string } | null>(null);
  let allow = $state<HTMLButtonElement>();
  let timer: ReturnType<typeof setTimeout> | undefined;

  onDestroy(() => {
    clearTimeout(timer);
    // How it ended was read here, and is not told again next time.
    if (pairing && !open && !busy) void browserMcp.closePairing();
  });

  let told = $derived(
    pairing
      ? pairingState(pairing)
      : failed
        ? m.mcp_address_not_open()
        : enabled
          ? m.mcp_address_new_help()
          : m.mcp_address_new_help_off(),
  );

  async function toggle() {
    if (busy) return;
    busy = true;
    failed = false;
    if (open) await browserMcp.closePairing();
    else failed = !(await browserMcp.openPairing());
    busy = false;
  }

  async function copy() {
    if (url === null) return;
    copyFailed = !(await browserMcp.copy(url));
    copied = !copyFailed;
    clearTimeout(timer);
    timer = setTimeout(() => (copied = false), SAID_MS);
  }

  async function disconnect(grant: BrowserMcpGrant) {
    if (leaving !== null) return;
    leaving = grant.id;
    problem = null;
    const result = await browserMcp.revoke(grant.id);
    leaving = null;
    if (!result.done) problem = { id: grant.id, text: appProblem(result.problem, grant.name) };
  }
</script>

<SettingsGroup title={m.mcp_address()} description={m.mcp_address_note()}>
  <SettingsRow
    settingId="mcp.address"
    title={m.mcp_address_value()}
    description={m.mcp_address_value_help()}
  >
    <div class="address">
      {#if url}<code>{url}</code>{/if}
      <Button
        size="compact"
        disabled={url === null}
        aria-label={`${copied ? m.mcp_copied() : m.mcp_copy()} · ${m.mcp_address_value()}`}
        onclick={() => void copy()}
      >
        {copied ? m.mcp_copied() : m.mcp_copy()}
      </Button>
    </div>
  </SettingsRow>
  {#if copyFailed}<p class="problem" role="alert">{m.mcp_copy_failed()}</p>{/if}
  <SettingsRow title={m.mcp_address_new()} description={told}>
    <Button
      bind:ref={allow}
      size="compact"
      pending={busy}
      onclick={(event) => void keepingFocus(event.currentTarget, toggle)}
    >
      {open ? m.action_cancel() : m.mcp_address_allow()}
    </Button>
  </SettingsRow>
  {#each browserMcp.grants() as grant (grant.id)}
    <SettingsRow
      title={grant.name}
      description={`${m.mcp_grant_since({
        when: ago(grant.created * 1000, now, formatLocale()),
      })} · ${lastUsed(grant.last_used, now)}`}
    >
      <Button
        size="compact"
        variant="ghost"
        aria-label={`${m.mcp_app_disconnect()} · ${grant.name}`}
        pending={leaving === grant.id}
        disabled={leaving !== null}
        onclick={(event) =>
          void keepingFocus(
            event.currentTarget,
            () => disconnect(grant),
            () => allow,
          )}
      >
        {m.mcp_app_disconnect()}
      </Button>
    </SettingsRow>
    {#if problem?.id === grant.id}<p class="problem" role="alert">{problem.text}</p>{/if}
  {/each}
  <span class="sr-only" role="status">
    {copied ? m.mcp_copied() : pairing || failed ? told : ""}
  </span>
</SettingsGroup>

<style>
  .address {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: 8px 12px;
  }

  code {
    color: var(--color-label-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-label);
    overflow-wrap: anywhere;
    user-select: text;
  }

  .problem {
    margin: 0;
    padding: 0 18px 14px;
    color: var(--color-danger);
    font-size: var(--text-label);
    line-height: 1.5;
  }
</style>
