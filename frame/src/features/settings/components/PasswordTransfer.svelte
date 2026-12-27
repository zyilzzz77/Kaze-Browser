<script lang="ts">
  import { onDestroy } from "svelte";
  import {
    commands,
    type PasswordImportPreview,
    type PasswordTransferProblem,
  } from "$shared/ipc/bindings";
  import * as notices from "$session/notice.svelte";
  import * as m from "$shared/i18n/messages";
  import { MoreHorizontalIcon } from "@hugeicons/core-free-icons";
  import Button from "$shared/ui/Button";
  import Icon from "$shared/ui/Icon";
  import AccountDialog from "./account/AccountDialog.svelte";

  // The menu weighs more than the page it stands on.
  const loadMenu = () => import("$shared/ui/Menu");

  let {
    space,
    disabled = false,
    canExport,
    onproblem,
    onimported,
  }: {
    /** The Space whose vault is meant. */
    space: string | null;
    disabled?: boolean;
    canExport: boolean;
    /** What went wrong, for the list to say; null once it is tried again. */
    onproblem: (problem: string | null) => void;
    onimported: () => void;
  } = $props();

  let running = $state<"read" | "import" | "export" | null>(null);
  let preview = $state.raw<PasswordImportPreview | null>(null);
  let confirmingExport = $state(false);

  const problems: Record<PasswordTransferProblem, () => string> = {
    private: m.password_transfer_private,
    unsupported: m.password_transfer_unsupported,
    too_large: m.password_import_too_large,
    unknown_format: m.password_import_unknown_format,
    failed: m.password_transfer_failed,
  };

  let changes = $derived((preview?.new ?? 0) + (preview?.updated ?? 0));
  let left = $derived(
    preview === null
      ? []
      : [
          preview.duplicates > 0 && m.password_import_duplicates({ count: preview.duplicates }),
          preview.insecure > 0 && m.password_import_insecure({ count: preview.insecure }),
          preview.invalid > 0 && m.password_import_invalid({ count: preview.invalid }),
          preview.other_kinds > 0 && m.password_import_other_kinds({ count: preview.other_kinds }),
        ].filter((line) => line !== false),
  );

  function discard() {
    const read = preview;
    preview = null;
    if (read) void commands.autofillImportDiscard(read.ticket).catch(() => false);
  }
  // Native would drop what it read by itself, only later.
  onDestroy(discard);

  async function read() {
    if (running) return;
    running = "read";
    onproblem(null);
    try {
      const answer = await commands.autofillImportRead(space);
      if (answer.kind === "ready") preview = answer.preview;
      else if (answer.kind === "problem") onproblem(problems[answer.problem]());
    } catch {
      onproblem(m.password_transfer_failed());
    } finally {
      running = null;
    }
  }

  async function confirmImport() {
    const read = preview;
    if (!read || running) return;
    running = "import";
    try {
      const outcome = await commands.autofillImportConfirm(read.ticket);
      if (outcome.kind === "saved") {
        notices.show(m.password_import_done({ count: outcome.saved }), "data");
        if (outcome.left_out > 0)
          onproblem(m.password_import_left_out({ count: outcome.left_out }));
        onimported();
      } else {
        onproblem(
          outcome.kind === "expired" ? m.password_import_expired() : m.password_transfer_failed(),
        );
      }
    } catch {
      onproblem(m.password_transfer_failed());
    } finally {
      preview = null;
      running = null;
    }
  }

  async function confirmExport() {
    if (running) return;
    running = "export";
    onproblem(null);
    try {
      const outcome = await commands.autofillExport(space);
      if (outcome.kind === "saved") {
        notices.show(m.password_export_done({ count: outcome.saved }), "data");
        if (outcome.left_out > 0)
          onproblem(m.password_export_left_out({ count: outcome.left_out }));
      } else if (outcome.kind === "problem") {
        onproblem(problems[outcome.problem]());
      }
    } catch {
      onproblem(m.password_transfer_failed());
    } finally {
      confirmingExport = false;
      running = null;
    }
  }
</script>

{#await loadMenu() then { default: Menu }}
  <Menu
    label={m.vault_more()}
    triggerClass="ui-control ui-control-icon ui-shine ui-shine-press"
    align="end"
    entries={[
      {
        kind: "item",
        id: "import",
        label: m.password_import_button(),
        disabled: disabled || running !== null,
      },
      {
        kind: "item",
        id: "export",
        label: m.password_export_button(),
        disabled: disabled || !canExport || running !== null,
      },
    ]}
    onselect={(id) => {
      if (id === "import") void read();
      else {
        onproblem(null);
        confirmingExport = true;
      }
    }}
  >
    {#snippet trigger()}<Icon icon={MoreHorizontalIcon} size={16} />{/snippet}
  </Menu>
{/await}

<AccountDialog
  bind:open={
    () => preview !== null,
    (open) => {
      if (!open && running === null) discard();
    }
  }
  title={m.password_import_title()}
  description={preview
    ? m.password_import_summary({
        found: preview.found,
        added: preview.new,
        updated: preview.updated,
        skipped: preview.found - changes,
      })
    : ""}
>
  <form
    onsubmit={(event) => {
      event.preventDefault();
      void confirmImport();
    }}
  >
    {#if left.length > 0}
      <ul class="left">
        {#each left as line (line)}<li>{line}</li>{/each}
      </ul>
    {/if}
    <footer>
      <Button disabled={running !== null} onclick={discard}>{m.action_cancel()}</Button>
      {#if changes > 0}
        <Button type="submit" variant="primary" pending={running === "import"}>
          {m.password_import_confirm()}
        </Button>
      {/if}
    </footer>
  </form>
</AccountDialog>

<AccountDialog
  bind:open={
    () => confirmingExport,
    (open) => {
      if (!open && running === null) confirmingExport = false;
    }
  }
  title={m.password_export_title()}
  description={m.password_export_warning()}
>
  <form
    onsubmit={(event) => {
      event.preventDefault();
      void confirmExport();
    }}
  >
    <footer>
      <Button disabled={running !== null} onclick={() => (confirmingExport = false)}>
        {m.action_cancel()}
      </Button>
      <Button type="submit" variant="danger" pending={running === "export"}>
        {m.password_export_confirm()}
      </Button>
    </footer>
  </form>
</AccountDialog>

<style>
  .left {
    display: grid;
    margin: 0;
    font-size: var(--text-label);
    gap: 4px;
    padding: 0;
    color: var(--color-muted);
    list-style: none;
  }
</style>
