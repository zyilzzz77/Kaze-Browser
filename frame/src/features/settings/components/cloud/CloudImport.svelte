<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import * as m from "$shared/i18n/messages";
  import {
    commands,
    type CloudBackup,
    type CloudCategory,
    type CloudImportReport,
  } from "$shared/ipc/bindings";
  import Button from "$shared/ui/Button";
  import Checkbox from "$shared/ui/Checkbox";
  import Field from "$shared/ui/Field";
  import SegmentedControl from "$shared/ui/SegmentedControl";
  import { categories, problemText, savedAt } from "../../lib/cloud-sync";
  import AccountDialog from "../account/AccountDialog.svelte";

  let {
    hasPassphrase,
    progress,
    onrestored,
    onclose,
  }: {
    /** One is known already, so it need not be typed. */
    hasPassphrase: boolean;
    /** What the restore is doing, in words. */
    progress: string | null;
    onrestored: (report: CloudImportReport) => void;
    onclose: () => void;
  } = $props();

  const uid = $props.id();
  let backups = $state.raw<CloudBackup[] | null>(null);
  let chosen = $state<string | null>(null);
  /** Categories the person does not want. */
  let left = $state.raw<CloudCategory[]>([]);
  let mode = $state("merge");
  let passphrase = $state("");
  let remember = $state(true);
  let running = $state(false);
  let error = $state<string | null>(null);
  let wrong = $state<string | null>(null);

  let backup = $derived(backups?.find((one) => one.folder_id === chosen) ?? null);
  let wanted = $derived(
    backup?.categories.map((one) => one.category).filter((category) => !left.includes(category)) ??
      [],
  );
  let vault = $derived(wanted.includes("passwords"));

  onDestroy(() => (passphrase = ""));
  onMount(() => void load());

  async function load() {
    error = null;
    backups = null;
    try {
      const answer = await commands.cloudSyncListBackups();
      if (answer.status === "error") {
        error = problemText(answer.error);
        return;
      }
      backups = answer.data;
      chosen = answer.data[0]?.folder_id ?? null;
    } catch {
      error = m.cloud_problem_failed();
    }
  }

  function take(category: CloudCategory, checked: boolean) {
    left = left.filter((one) => one !== category);
    if (!checked) left = [...left, category];
  }

  async function restore(event: SubmitEvent) {
    event.preventDefault();
    if (running || !backup || wanted.length === 0) return;
    error = null;
    wrong = null;
    if (vault && !hasPassphrase && passphrase === "") {
      wrong = m.cloud_problem_needs_passphrase();
      return;
    }
    running = true;
    try {
      const answer = await commands.cloudSyncImport({
        folder_id: backup.folder_id,
        categories: wanted,
        replace: mode === "replace",
        passphrase: vault && passphrase !== "" ? passphrase : null,
        remember,
      });
      if (answer.status === "ok") onrestored(answer.data);
      else if (answer.error === "wrong_passphrase" || answer.error === "needs_passphrase")
        wrong = problemText(answer.error);
      else error = problemText(answer.error);
    } catch {
      error = m.cloud_problem_failed();
    } finally {
      running = false;
    }
  }
</script>

<AccountDialog
  bind:open={
    () => true,
    (open) => {
      if (!open && !running) onclose();
    }
  }
  title={m.cloud_import()}
  description={m.cloud_import_help()}
  width={540}
>
  <form onsubmit={(event) => void restore(event)}>
    {#if backups === null && error === null}
      <p class="state" role="status">{m.cloud_import_loading()}</p>
    {:else if backups === null}
      <Button onclick={() => void load()}>{m.cloud_retry()}</Button>
    {:else if backups.length === 0}
      <p class="state">{m.cloud_import_none()}</p>
    {:else}
      <fieldset disabled={running}>
        <legend>{m.cloud_import_version()}</legend>
        <div class="versions scrolls">
          {#each backups as one (one.folder_id)}
            <label class="version">
              <input
                type="radio"
                name={`${uid}-backup`}
                value={one.folder_id}
                bind:group={chosen}
              />
              <span>
                <strong>{m.cloud_version({ version: one.version })}</strong>
                <small>
                  {[savedAt(one.saved_at), one.device].filter(Boolean).join(" · ")}
                </small>
              </span>
            </label>
          {/each}
        </div>
      </fieldset>
      <fieldset disabled={running}>
        <legend>{m.cloud_import_what()}</legend>
        <ul>
          {#each backup?.categories ?? [] as one (one.category)}
            <li>
              <Checkbox
                label={categories[one.category].title()}
                checked={!left.includes(one.category)}
                disabled={running}
                onchange={(checked) => take(one.category, checked)}
              />
              <span class="count">{one.items}</span>
            </li>
          {/each}
        </ul>
      </fieldset>
      <div class="mode">
        <SegmentedControl
          label={m.cloud_import_mode()}
          full
          disabled={running}
          options={[
            { value: "merge", label: m.cloud_merge() },
            { value: "replace", label: m.cloud_replace() },
          ]}
          bind:value={mode}
        />
        <p>{mode === "merge" ? m.cloud_merge_help() : m.cloud_replace_help()}</p>
      </div>
      {#if vault}
        <Field
          label={m.cloud_passphrase()}
          type="password"
          autocomplete="off"
          placeholder={hasPassphrase ? m.cloud_passphrase_kept() : undefined}
          disabled={running}
          error={wrong ?? undefined}
          bind:value={passphrase}
        />
        {#if passphrase !== ""}
          <Checkbox
            label={m.cloud_passphrase_remember()}
            checked={remember}
            disabled={running}
            onchange={(checked) => (remember = checked)}
          />
        {/if}
      {/if}
    {/if}
    {#if error}<p class="problem" role="alert">{error}</p>{/if}
    <footer>
      <span class="progress" role="status">{running ? (progress ?? "") : ""}</span>
      <Button disabled={running} onclick={onclose}>{m.cloud_cancel()}</Button>
      <Button
        type="submit"
        variant="primary"
        pending={running}
        disabled={backup === null || wanted.length === 0}
      >
        {m.cloud_import_now()}
      </Button>
    </footer>
  </form>
</AccountDialog>

<style>
  form {
    display: grid;
    gap: 16px;
  }

  fieldset {
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }

  legend {
    margin-block-end: 6px;
    padding: 0;
    color: var(--color-muted);
    font-size: var(--text-label);
    font-weight: 500;
  }

  .versions,
  ul {
    margin: 0;
    padding: 0;
    overflow: hidden auto;
    border-radius: var(--radius-inset);
    background: var(--color-fill);
    list-style: none;
  }

  .versions {
    max-height: 168px;
  }

  .version,
  li {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 34px;
    padding: 5px 12px;
  }

  .version:hover {
    background: var(--color-fill-hover);
  }

  .version input {
    flex: none;
    margin: 0;
    accent-color: var(--color-accent);
  }

  .version > span {
    display: grid;
    min-width: 0;
  }

  .version strong {
    color: var(--color-text);
    font-size: var(--text-body);
    font-weight: 500;
    line-height: 18px;
  }

  small,
  .count,
  .state,
  .progress,
  .mode p {
    margin: 0;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.5;
  }

  .count {
    margin-inline-start: auto;
    font-variant-numeric: tabular-nums;
  }

  .mode {
    display: grid;
    gap: 8px;
  }

  .problem {
    margin: 0;
    color: var(--color-danger);
    font-size: var(--text-label);
  }

  .progress {
    margin-inline-end: auto;
    align-self: center;
  }
</style>
