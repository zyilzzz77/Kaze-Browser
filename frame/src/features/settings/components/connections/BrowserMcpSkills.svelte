<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import type {
    BrowserMcpSkillActionResult,
    BrowserMcpSkillTarget,
    BrowserMcpSkillsStatus,
  } from "$shared/ipc/bindings";
  import { browserMcp } from "$domain/browser-mcp";
  import * as m from "$shared/i18n/messages";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import Fold from "$shared/ui/Fold";
  import Icon from "$shared/ui/Icon";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import ArrowDown01Icon from "@hugeicons/core-free-icons/ArrowDown01Icon";

  const COPIED_MS = 1800;

  let status = $state.raw<BrowserMcpSkillsStatus | null>(null);
  let unread = $state(false);
  let reading = $state(false);
  let acting = $state<string | null>(null);
  let copied = $state(false);
  let copyFailed = $state(false);
  let otherOpen = $state(false);
  let notes = $state<Record<string, { tone: "done" | "problem"; text: string }>>({});
  let timer: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => clearTimeout(timer));

  const inView = (target: BrowserMcpSkillTarget) =>
    target.detected || target.state !== "not_installed" || target.id in notes;
  let detected = $derived(status?.targets.filter(inView) ?? []);
  let others = $derived(status?.targets.filter((target) => !inView(target)) ?? []);

  async function read() {
    if (reading) return;
    reading = true;
    const found = await browserMcp.skillsStatus();
    reading = false;
    unread = found === null;
    if (found) status = found;
  }
  onMount(() => void read());

  function stateLabel(state: BrowserMcpSkillTarget["state"]): string {
    switch (state) {
      case "up_to_date":
        return m.mcp_skill_state_up_to_date();
      case "update_available":
        return m.mcp_skill_state_update_available();
      case "unreadable":
        return m.mcp_skill_state_unreadable();
      default:
        return m.mcp_skill_state_not_installed();
    }
  }

  async function runAction(target: BrowserMcpSkillTarget, action: "install" | "uninstall") {
    if (acting !== null) return;
    acting = target.id;
    delete notes[target.id];
    const result: BrowserMcpSkillActionResult =
      action === "install"
        ? await browserMcp.installSkill(target.id)
        : await browserMcp.uninstallSkill(target.id);
    await read();
    if (!result.done) {
      notes[target.id] = {
        tone: "problem",
        text: result.error ?? m.mcp_skill_action_failed(),
      };
    } else if (action === "uninstall") {
      notes[target.id] = {
        tone: "done",
        text: m.mcp_skill_removed(),
      };
    } else if (!result.changed) {
      notes[target.id] = {
        tone: "done",
        text: m.mcp_skill_already_current(),
      };
    } else if (result.backup) {
      notes[target.id] = {
        tone: "done",
        text: m.mcp_skill_updated_with_backup({ backup: result.backup }),
      };
    } else {
      notes[target.id] = {
        tone: "done",
        text: m.mcp_skill_installed(),
      };
    }
    acting = null;
  }

  async function copySkill() {
    copyFailed = false;
    const markdown = await browserMcp.skillMarkdown();
    if (!markdown) {
      copyFailed = true;
      return;
    }
    try {
      await navigator.clipboard.writeText(markdown);
      copied = true;
      clearTimeout(timer);
      timer = setTimeout(() => (copied = false), COPIED_MS);
    } catch {
      copyFailed = true;
    }
  }
</script>

<SettingsGroup title={m.mcp_skills_group()}>
  <div class="lead" data-setting="mcp.skills">
    <div class="summary">
      <div class="copy">
        <p>{m.mcp_skills_help()}</p>
        {#if status}
          <div class="badges">
            <Badge>{m.mcp_skills_prompts_badge({ count: status.prompt_count })}</Badge>
            <Badge>{m.mcp_skills_tools_badge({ count: status.tool_count })}</Badge>
          </div>
        {/if}
      </div>
      <Button size="compact" variant="secondary" onclick={() => void copySkill()}>
        {copied ? m.mcp_copied() : m.mcp_skills_copy()}
      </Button>
    </div>
    {#if copyFailed}
      <p class="problem" role="alert">{m.mcp_copy_failed()}</p>
    {/if}
  </div>

  {#if unread}
    <div class="line">
      <p class="problem" role="alert">{m.mcp_skills_unread()}</p>
      <Button size="compact" pending={reading} onclick={() => void read()}>
        {m.mcp_apps_retry()}
      </Button>
    </div>
  {:else if !status}
    <div class="line"><p role="status">{m.mcp_apps_reading()}</p></div>
  {:else if detected.length === 0}
    <div class="line"><p>{m.mcp_skills_none()}</p></div>
  {/if}

  {#if detected.length > 0}
    <ul aria-label={m.mcp_skills_group()}>
      {#each detected as target (target.id)}
        {@const note = notes[target.id]}
        <li data-skill-target={target.id}>
          <div class="copy">
            <h3>{target.name}</h3>
            <p>
              <span class="status" data-state={target.state}>
                <span class="dot" aria-hidden="true"></span>{stateLabel(target.state)}
              </span>
            </p>
            <p class="file">{target.file}</p>
            {#if note}
              <p
                class="note"
                class:problem={note.tone === "problem"}
                role={note.tone === "problem" ? "alert" : "status"}
              >
                {note.text}
              </p>
            {/if}
          </div>
          <div class="actions">
            {#if target.state === "not_installed"}
              <Button
                size="compact"
                variant="secondary"
                aria-label={`${m.mcp_skill_install()} · ${target.name}`}
                pending={acting === target.id}
                disabled={acting !== null}
                onclick={() => void runAction(target, "install")}
              >
                {m.mcp_skill_install()}
              </Button>
            {:else if target.state === "update_available"}
              <Button
                size="compact"
                variant="secondary"
                aria-label={`${m.mcp_skill_update()} · ${target.name}`}
                pending={acting === target.id}
                disabled={acting !== null}
                onclick={() => void runAction(target, "install")}
              >
                {m.mcp_skill_update()}
              </Button>
              <Button
                size="compact"
                variant="ghost"
                aria-label={`${m.mcp_skill_remove()} · ${target.name}`}
                disabled={acting !== null}
                onclick={() => void runAction(target, "uninstall")}
              >
                {m.mcp_skill_remove()}
              </Button>
            {:else if target.state === "up_to_date"}
              <Button
                size="compact"
                variant="ghost"
                aria-label={`${m.mcp_skill_remove()} · ${target.name}`}
                pending={acting === target.id}
                disabled={acting !== null}
                onclick={() => void runAction(target, "uninstall")}
              >
                {m.mcp_skill_remove()}
              </Button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {/if}

  {#if others.length > 0}
    <div class="others">
      <button type="button" aria-expanded={otherOpen} onclick={() => (otherOpen = !otherOpen)}>
        {m.mcp_skills_other_harnesses()}
        <span class="chevron" data-open={otherOpen} aria-hidden="true">
          <Icon icon={ArrowDown01Icon} size={14} />
        </span>
      </button>
      {#if otherOpen}
        <Fold>
          <ul aria-label={m.mcp_skills_other_harnesses()}>
            {#each others as target (target.id)}
              <li data-skill-target={target.id}>
                <div class="copy">
                  <h3>{target.name}</h3>
                  <p class="file">{target.file}</p>
                </div>
                <Button
                  size="compact"
                  variant="secondary"
                  aria-label={`${m.mcp_skill_install()} · ${target.name}`}
                  pending={acting === target.id}
                  disabled={acting !== null}
                  onclick={() => void runAction(target, "install")}
                >
                  {m.mcp_skill_install()}
                </Button>
              </li>
            {/each}
          </ul>
        </Fold>
      {/if}
    </div>
  {/if}
</SettingsGroup>

<style>
  .lead {
    display: grid;
    gap: 8px;
    padding: 14px 18px;
  }

  .summary {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
  }

  .badges {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-block-start: 8px;
  }

  p {
    margin: 0;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.5;
  }

  .problem {
    color: var(--color-danger);
  }

  .line {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 0 18px 14px;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li[data-skill-target] {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    box-sizing: border-box;
    min-height: var(--row-page);
    padding: 12px 18px;
  }

  li[data-skill-target]::before {
    content: "";
    position: absolute;
    inset-block-start: 0;
    inset-inline: 16px 0;
    height: 1px;
    background: var(--color-border);
  }

  .copy {
    flex: 1;
    min-width: 0;
  }

  .actions {
    display: flex;
    flex: none;
    align-items: center;
    gap: 8px;
  }

  h3 {
    margin: 0 0 2px;
    color: var(--color-text);
    font-size: var(--text-page-title);
    font-weight: 500;
    line-height: 19px;
    letter-spacing: -0.008em;
  }

  .status {
    display: inline-flex;
    align-items: baseline;
    gap: 6px;
  }

  .dot {
    flex: none;
    inline-size: 6px;
    block-size: 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-faint);
    translate: 0 -1px;
  }

  .status[data-state="up_to_date"] .dot {
    background: var(--color-success);
  }

  .status[data-state="update_available"] .dot {
    background: var(--color-warning);
  }

  .status[data-state="unreadable"] .dot {
    background: var(--color-danger);
  }

  .file {
    font-family: var(--font-mono);
    font-size: var(--text-caption);
    overflow-wrap: anywhere;
    user-select: text;
  }

  .note {
    margin-block-start: 6px;
    color: var(--color-text);
    overflow-wrap: anywhere;
  }

  .others {
    position: relative;
  }

  .others::before {
    content: "";
    position: absolute;
    inset-block-start: 0;
    inset-inline: 16px 0;
    height: 1px;
    background: var(--color-border);
  }

  .others button {
    display: flex;
    align-items: center;
    justify-content: space-between;
    inline-size: 100%;
    min-block-size: 44px;
    padding: 0 18px;
    border: 0;
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: var(--text-label);
    text-align: start;
    cursor: default;
  }

  .others button:hover {
    color: var(--color-text);
  }

  .others button:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -3px;
    border-radius: var(--radius-card);
  }

  .chevron {
    display: grid;
    transition: rotate var(--motion-fast) var(--ease-smooth);
  }

  .chevron[data-open="true"] {
    rotate: 180deg;
  }

  @media (prefers-reduced-motion: reduce) {
    .chevron {
      transition: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) .chevron {
    transition: none;
  }
</style>
