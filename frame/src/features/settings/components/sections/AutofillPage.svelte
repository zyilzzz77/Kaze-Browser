<script lang="ts">
  import { onMount } from "svelte";
  import * as m from "$shared/i18n/messages";
  import { commands, type AutofillVaultView, type SavedLoginView } from "$shared/ipc/bindings";
  import { preferences } from "$domain/preferences";
  import { tabs } from "$domain/tabs";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import Field from "$shared/ui/Field";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import SettingsRow from "$shared/ui/SettingsRow";
  import Switch from "$shared/ui/Switch";
  import { Cancel01Icon, Delete02Icon } from "@hugeicons/core-free-icons";
  import * as notices from "$session/notice.svelte";
  import SavedPasswords from "../SavedPasswords.svelte";
  import VaultAction from "../VaultAction.svelte";
  import LazyView from "$shared/ui/LazyView";

  const loadPaymentCards = () => import("../PaymentCards.svelte");

  let vault = $state<AutofillVaultView | null>(null);
  let loading = $state(true);
  let busy = $state(false);
  let error = $state<string | null>(null);

  // One empty list for as long as there is none, so nothing seems to change.
  const none: SavedLoginView[] = [];
  let answers = $derived(vault?.form_entries ?? []);
  let never = $derived(vault?.never_save ?? []);
  let activeSpaceId = $derived(tabs.activeSpace()?.id ?? null);
  let activeSpaceName = $derived(vault?.space_name ?? tabs.activeSpace()?.name ?? "Current Space");
  let savePasswordsPref = $derived(preferences.value("autofill.save-passwords") !== "false");
  let autoSavePref = $derived(preferences.value("autofill.auto-save-passwords") === "true");
  let saveCardsPref = $derived(preferences.value("autofill.save-cards") !== "false");
  let saveFormsPref = $derived(preferences.value("autofill.save-forms") !== "false");

  async function refresh() {
    loading = true;
    error = null;
    try {
      vault = await commands.autofillVaultList(activeSpaceId);
    } catch {
      error = "Could not load Autofill vault.";
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void refresh();
  });

  $effect(() => {
    void activeSpaceId;
    void refresh();
  });

  async function deleteFormEntry(id: string) {
    await commands.autofillFormEntryDelete(id, activeSpaceId);
    await refresh();
  }

  async function clearAllFormEntries() {
    if (busy) return;
    busy = true;
    try {
      await commands.autofillFormEntriesClear(activeSpaceId);
      await refresh();
      notices.show(m.vault_answers_cleared(), "data");
    } finally {
      busy = false;
    }
  }

  let neverDraft = $state("");
  async function addNeverSave(event: SubmitEvent) {
    event.preventDefault();
    if (busy || neverDraft.trim() === "") return;
    busy = true;
    error = null;
    try {
      const ok = await commands.autofillNeverSaveAdd(neverDraft.trim(), activeSpaceId);
      if (!ok) {
        error = m.autofill_never_add_failed();
        return;
      }
      neverDraft = "";
      await refresh();
    } catch {
      error = m.autofill_never_add_failed();
    } finally {
      busy = false;
    }
  }

  async function removeNeverSave(origin: string, category: string) {
    await commands.autofillNeverSaveRemove(origin, category, activeSpaceId);
    await refresh();
  }
</script>

<div class="autofill-page" data-setting="autofill.root">
  <div class="vault-header">
    <div class="vault-scope">
      <Badge tone="accent" dot>Vault: {activeSpaceName}</Badge>
      <span class="vault-hint">Isolated to this Space · Encrypted with Windows DPAPI</span>
    </div>
    {#if error}
      <p class="vault-error" role="alert">{error}</p>
    {/if}
  </div>

  <SettingsGroup title={m.autofill_group_preferences()}>
    <SettingsRow
      settingId="autofill.save-passwords"
      title={m.autofill_pref_passwords()}
      description={m.autofill_pref_passwords_help()}
    >
      <Switch
        label={m.autofill_pref_passwords()}
        labelHidden
        checked={savePasswordsPref}
        onchange={(checked) => void preferences.set("autofill.save-passwords", String(checked))}
      />
    </SettingsRow>
    <SettingsRow
      settingId="autofill.auto-save-passwords"
      title={m.autofill_pref_auto_save()}
      description={m.autofill_pref_auto_save_help()}
    >
      <Switch
        label={m.autofill_pref_auto_save()}
        labelHidden
        disabled={!savePasswordsPref}
        checked={autoSavePref}
        onchange={(checked) =>
          void preferences.set("autofill.auto-save-passwords", String(checked))}
      />
    </SettingsRow>
    <SettingsRow
      settingId="autofill.save-cards"
      title={m.autofill_pref_cards()}
      description={m.autofill_pref_cards_help()}
    >
      <Switch
        label={m.autofill_pref_cards()}
        labelHidden
        checked={saveCardsPref}
        onchange={(checked) => void preferences.set("autofill.save-cards", String(checked))}
      />
    </SettingsRow>
    <SettingsRow
      settingId="autofill.save-forms"
      title={m.autofill_pref_forms()}
      description={m.autofill_pref_forms_help()}
    >
      <Switch
        label={m.autofill_pref_forms()}
        labelHidden
        checked={saveFormsPref}
        onchange={(checked) => void preferences.set("autofill.save-forms", String(checked))}
      />
    </SettingsRow>
  </SettingsGroup>

  <SavedPasswords
    logins={vault?.logins ?? none}
    space={activeSpaceId}
    disabled={vault?.is_private}
    {loading}
    onchanged={() => void refresh()}
  />

  <LazyView
    loader={loadPaymentCards}
    loadingLabel={m.surface_loading()}
    failureLabel={m.surface_render_failed()}
    retryLabel={m.surface_retry()}
  >
    {#snippet children(PaymentCards)}<PaymentCards
        cards={vault?.cards ?? []}
        space={activeSpaceId}
        disabled={vault?.is_private}
        {loading}
        onchanged={() => void refresh()}
      />{/snippet}
  </LazyView>

  <SettingsGroup title={m.autofill_group_forms()} count={String(answers.length)}>
    {#snippet actions()}
      <Button disabled={busy || answers.length === 0} onclick={() => void clearAllFormEntries()}>
        {m.autofill_clear_forms()}
      </Button>
    {/snippet}
    {#if answers.length === 0}
      <p class="empty-copy">{loading ? m.surface_loading() : m.vault_answers_empty()}</p>
    {:else}
      <ul class="vault-list">
        {#each answers as entry (entry.id)}
          <li class="vault-row">
            <div class="vault-row-main">
              <strong>{entry.value}</strong>
              <span class="vault-meta">{entry.field_key}</span>
            </div>
            <VaultAction
              icon={Delete02Icon}
              label={m.vault_delete_answer()}
              danger
              onclick={() => void deleteFormEntry(entry.id)}
            />
          </li>
        {/each}
      </ul>
    {/if}
  </SettingsGroup>

  <SettingsGroup title={m.autofill_group_never()} count={String(never.length)}>
    <form class="site-form" onsubmit={(event) => void addNeverSave(event)}>
      <Field
        label={m.autofill_never_add_label()}
        labelHidden
        placeholder="https://example.com"
        autocomplete="off"
        spellcheck={false}
        bind:value={neverDraft}
      />
      <Button type="submit" variant="secondary" disabled={busy || vault?.is_private}>
        {m.autofill_never_add_button()}
      </Button>
    </form>
    {#if never.length === 0}
      <p class="empty-copy">{m.autofill_never_empty()}</p>
    {:else}
      <ul class="vault-list">
        {#each never as item (`${item.origin}:${item.category}`)}
          <li class="vault-row">
            <div class="vault-row-main">
              <strong>{item.origin}</strong>
              <span class="vault-meta">{item.category}</span>
            </div>
            <VaultAction
              icon={Cancel01Icon}
              label={m.vault_remove_site()}
              onclick={() => void removeNeverSave(item.origin, item.category)}
            />
          </li>
        {/each}
      </ul>
    {/if}
  </SettingsGroup>
</div>

<style>
  .autofill-page {
    display: grid;
    gap: 16px;
  }

  .vault-header {
    display: grid;
    gap: 6px;
    padding: 12px 14px;
    border-radius: var(--radius-card);
    background: var(--color-card);
    box-shadow: var(--shadow-card);
  }

  .vault-scope {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }

  .vault-hint,
  .vault-meta {
    margin: 0;
    font-size: var(--text-label);
    color: var(--color-muted);
  }

  .vault-error {
    margin: 0;
    font-size: var(--text-label);
    color: var(--color-danger);
  }

  .site-form {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: 10px;
    padding: 10px 12px 10px 16px;
    border-bottom: 1px solid var(--color-border);
  }

  .empty-copy {
    margin: 0;
    padding: 18px 16px;
    font-size: var(--text-label);
    color: var(--color-muted);
  }

  .vault-list {
    margin: 0;
    padding: 4px 0;
    list-style: none;
  }

  .vault-row {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    column-gap: 12px;
    min-height: 48px;
    padding: 6px 12px 6px 16px;
    transition: background-color var(--motion-instant) var(--ease-smooth);
  }

  .vault-row:is(:hover, :focus-within) {
    background: var(--row-hover);
  }

  .vault-row + .vault-row::before {
    content: "";
    position: absolute;
    inset-inline: 16px 0;
    top: 0;
    height: 1px;
    background: var(--color-border);
  }

  .vault-row-main {
    display: grid;
    min-width: 0;
  }

  .vault-row-main > * {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .vault-row-main strong {
    font-size: var(--text-body);
    font-weight: 500;
    line-height: 18px;
    color: var(--color-text);
  }
</style>
