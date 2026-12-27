<script lang="ts">
  import { onDestroy } from "svelte";
  import * as m from "$shared/i18n/messages";
  import { commands } from "$shared/ipc/bindings";
  import Button from "$shared/ui/Button";
  import Checkbox from "$shared/ui/Checkbox";
  import Field from "$shared/ui/Field";
  import { longEnough, problemText } from "../../lib/cloud-sync";
  import AccountDialog from "../account/AccountDialog.svelte";

  let {
    onset,
    onskip,
    onclose,
  }: {
    /** The passphrase is known now. */
    onset: () => void;
    /** Go on without logins; offered only where something waits. */
    onskip?: () => void;
    onclose: () => void;
  } = $props();

  let passphrase = $state("");
  let again = $state("");
  let remember = $state(true);
  let busy = $state(false);
  let error = $state<string | null>(null);

  onDestroy(() => {
    passphrase = "";
    again = "";
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    error = null;
    if (!longEnough(passphrase)) {
      error = m.cloud_passphrase_short();
      return;
    }
    if (passphrase !== again) {
      error = m.cloud_passphrase_differs();
      return;
    }
    busy = true;
    try {
      const answer = await commands.cloudSyncSetPassphrase(passphrase, remember);
      if (answer.status === "error") error = problemText(answer.error);
      else onset();
    } catch {
      error = m.cloud_problem_failed();
    } finally {
      busy = false;
    }
  }
</script>

<AccountDialog
  bind:open={
    () => true,
    (open) => {
      if (!open && !busy) onclose();
    }
  }
  title={m.cloud_passphrase_title()}
  description={m.cloud_passphrase_help()}
>
  <form onsubmit={(event) => void save(event)}>
    <Field
      label={m.cloud_passphrase()}
      type="password"
      autocomplete="new-password"
      autofocus
      bind:value={passphrase}
    />
    <Field
      label={m.cloud_passphrase_again()}
      type="password"
      autocomplete="new-password"
      error={error ?? undefined}
      bind:value={again}
    />
    <Checkbox
      label={m.cloud_passphrase_remember()}
      description={m.cloud_passphrase_remember_help()}
      checked={remember}
      onchange={(checked) => (remember = checked)}
    />
    <footer>
      {#if onskip}
        <Button variant="ghost" disabled={busy} onclick={onskip}>
          {m.cloud_passphrase_skip()}
        </Button>
      {/if}
      <Button disabled={busy} onclick={onclose}>{m.cloud_cancel()}</Button>
      <Button type="submit" variant="primary" pending={busy}>{m.cloud_passphrase_save()}</Button>
    </footer>
  </form>
</AccountDialog>

<style>
  form {
    display: grid;
    gap: 14px;
  }
</style>
