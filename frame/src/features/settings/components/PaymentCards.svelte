<script lang="ts">
  import { onDestroy } from "svelte";
  import {
    commands,
    type CardKindView,
    type CardSecretsView,
    type SavedCardView,
  } from "$shared/ipc/bindings";
  import * as m from "$shared/i18n/messages";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import Checkbox from "$shared/ui/Checkbox";
  import Field from "$shared/ui/Field";
  import SegmentedControl from "$shared/ui/SegmentedControl";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import {
    brandName,
    brandOf,
    codeLength,
    digitsOf,
    readPasted,
    validCode,
    validNumber,
  } from "../lib/card-model";

  let {
    cards,
    space,
    disabled = false,
    loading = false,
    onchanged,
  }: {
    cards: SavedCardView[];
    space: string | null;
    disabled?: boolean;
    loading?: boolean;
    onchanged: () => void;
  } = $props();

  /** How long a number stays readable once shown. */
  const SHOWN_MS = 20_000;

  const kinds: Array<{ value: CardKindView; label: string }> = [
    { value: "virtual", label: m.card_kind_virtual() },
    { value: "credit", label: m.card_kind_credit() },
    { value: "debit", label: m.card_kind_debit() },
  ];

  let editing = $state.raw<SavedCardView | "new" | null>(null);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let pasted = $state("");
  let pasteFailed = $state(false);
  let kind = $state<CardKindView>("credit");
  let nickname = $state("");
  let number = $state("");
  let month = $state("");
  let year = $state("");
  let holder = $state("");
  let keepCode = $state(false);
  let code = $state("");
  let postal = $state("");
  let country = $state("");

  let stored = $derived(editing !== null && editing !== "new" ? editing : null);
  let brand = $derived(number.trim() === "" ? (stored?.brand ?? "unknown") : brandOf(number));
  let numberWrong = $derived(digitsOf(number).length >= 13 && !validNumber(number));
  let codeWrong = $derived(
    keepCode && code !== "" && (brand === "unknown" || code.length >= codeLength(brandOf(number)))
      ? number.trim() !== "" && !validCode(code, brandOf(number))
      : false,
  );
  // A code kept already stays unless the number changes.
  let codeKept = $derived(stored?.has_code === true && number.trim() === "");

  let shown = $state.raw<{ id: string; secrets: CardSecretsView } | null>(null);
  let hideTimer: ReturnType<typeof setTimeout> | undefined;

  function hide() {
    clearTimeout(hideTimer);
    shown = null;
  }

  function wipe() {
    pasted = number = code = "";
    pasteFailed = false;
    error = null;
  }

  onDestroy(() => {
    hide();
    wipe();
  });

  function edit(card: SavedCardView | "new") {
    wipe();
    hide();
    editing = card;
    const from = card === "new" ? null : card;
    kind = from?.kind ?? "credit";
    nickname = from?.nickname ?? "";
    month = from ? String(from.exp_month).padStart(2, "0") : "";
    year = from ? String(from.exp_year) : "";
    holder = from?.cardholder_name ?? "";
    keepCode = from?.has_code ?? false;
    postal = from?.billing_postal ?? "";
    country = from?.billing_country ?? "";
  }

  function close() {
    wipe();
    editing = null;
  }

  function fillFromPaste() {
    const card = readPasted(pasted);
    pasteFailed = card === null && pasted.trim() !== "";
    if (!card) return;
    number = card.number;
    month = card.month;
    year = card.year;
    code = card.code;
    kind = "virtual";
    // The line itself is not kept on screen once it is in its fields.
    pasted = "";
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    busy = true;
    error = null;
    try {
      const answer = await commands.autofillCardSave({
        id: stored?.id ?? null,
        space_id: space,
        nickname: nickname.trim(),
        cardholder_name: holder.trim(),
        pan: number.trim() === "" ? null : number.trim(),
        exp_month: Number.parseInt(month, 10) || 0,
        exp_year: Number.parseInt(year, 10) || 0,
        kind,
        keep_code: keepCode,
        code: keepCode && code.trim() !== "" ? code.trim() : null,
        billing_postal: postal.trim(),
        billing_country: country.trim(),
      });
      if (!answer.ok) {
        error = answer.error ?? m.card_save_failed();
        return;
      }
      close();
      onchanged();
    } catch {
      error = m.card_save_failed();
    } finally {
      busy = false;
    }
  }

  async function reveal(card: SavedCardView) {
    if (shown?.id === card.id) {
      hide();
      return;
    }
    hide();
    try {
      const secrets = await commands.autofillCardReveal(card.id, space);
      if (!secrets) {
        error = m.card_reveal_failed();
        return;
      }
      shown = { id: card.id, secrets };
      hideTimer = setTimeout(hide, SHOWN_MS);
    } catch {
      error = m.card_reveal_failed();
    }
  }

  async function remove(card: SavedCardView) {
    if (busy) return;
    busy = true;
    hide();
    try {
      await commands.autofillCardDelete(card.id, space);
      if (stored?.id === card.id) close();
      onchanged();
    } catch {
      error = m.card_save_failed();
    } finally {
      busy = false;
    }
  }

  const grouped = (digits: string) => digits.replace(/(\d{4})(?=\d)/gu, "$1 ");
  const expiry = (card: SavedCardView) =>
    `${String(card.exp_month).padStart(2, "0")}/${String(card.exp_year).slice(-2)}`;
</script>

<svelte:window onblur={hide} />

<SettingsGroup title={m.autofill_group_cards()} description={m.card_group_help()}>
  <div class="bar">
    {#if error && editing === null}<p class="error" role="alert">{error}</p>{/if}
    <Button variant="secondary" disabled={disabled || loading} onclick={() => edit("new")}>
      {m.card_add()}
    </Button>
  </div>

  {#if editing !== null}
    <form class="editor" autocomplete="off" onsubmit={(event) => void save(event)}>
      {#if editing === "new"}
        <Field
          label={m.card_paste_label()}
          placeholder="4242424242424242|08/29|123"
          hint={pasteFailed ? m.card_paste_unread() : undefined}
          autocomplete="off"
          spellcheck={false}
          bind:value={pasted}
          oninput={fillFromPaste}
        />
      {/if}
      <SegmentedControl
        label={m.card_kind_label()}
        options={kinds}
        value={kind}
        onchange={(value) => (kind = kinds.find((one) => one.value === value)?.value ?? kind)}
      />
      <div class="grid">
        <Field
          label={m.card_nickname()}
          placeholder="Jago SaaS"
          maxlength={64}
          autocomplete="off"
          bind:value={nickname}
        />
        <Field
          label={stored ? m.card_number_keep() : m.card_number()}
          placeholder={stored ? `•••• ${stored.last4}` : "4242 4242 4242 4242"}
          hint={brand === "unknown" ? undefined : brandName(brand)}
          error={numberWrong ? m.card_number_wrong() : undefined}
          inputmode="numeric"
          autocomplete="off"
          spellcheck={false}
          bind:value={number}
        />
        <div class="pair">
          <Field
            label={m.card_month()}
            placeholder="08"
            inputmode="numeric"
            maxlength={2}
            bind:value={month}
          />
          <Field
            label={m.card_year()}
            placeholder="2029"
            inputmode="numeric"
            maxlength={4}
            bind:value={year}
          />
        </div>
        <Field label={m.card_holder()} autocomplete="off" bind:value={holder} />
        <Field label={m.card_postal()} maxlength={16} autocomplete="off" bind:value={postal} />
        <Field
          label={m.card_country()}
          placeholder="ID"
          maxlength={2}
          autocomplete="off"
          bind:value={country}
        />
      </div>
      <Checkbox
        checked={keepCode}
        label={m.card_keep_code()}
        description={m.card_keep_code_help()}
        onchange={(checked) => (keepCode = checked)}
      />
      {#if keepCode}
        <Field
          label={codeKept ? m.card_code_keep() : m.card_code()}
          type="password"
          inputmode="numeric"
          maxlength={4}
          autocomplete="off"
          error={codeWrong ? m.card_code_wrong() : undefined}
          bind:value={code}
        />
      {/if}
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <Button variant="ghost" disabled={busy} onclick={close}>{m.action_cancel()}</Button>
        <Button type="submit" variant="primary" pending={busy}>{m.card_save()}</Button>
      </div>
    </form>
  {/if}

  {#if cards.length === 0}
    <p class="empty">{loading ? m.surface_loading() : m.card_none()}</p>
  {:else}
    <ul class="list">
      {#each cards as card (card.id)}
        {@const secrets = shown?.id === card.id ? shown.secrets : null}
        <li>
          <div class="main">
            <span class="name">
              <Badge>{brandName(card.brand)}</Badge>
              {#if card.kind === "virtual"}<Badge tone="accent">VCC</Badge>{/if}
              <strong>{card.nickname || card.cardholder_name || brandName(card.brand)}</strong>
            </span>
            <span class="meta">
              <span class="digits">{secrets ? grouped(secrets.number) : `•••• ${card.last4}`}</span>
              · {expiry(card)}
              {#if secrets?.code}· <span class="digits">{secrets.code}</span>
              {:else if card.has_code}<Badge>{m.card_code_saved()}</Badge>{/if}
            </span>
          </div>
          <div class="actions">
            <Button variant="ghost" size="compact" onclick={() => void reveal(card)}>
              {secrets ? m.card_hide() : m.card_show()}
            </Button>
            <Button variant="ghost" size="compact" onclick={() => edit(card)}>
              {m.card_edit()}
            </Button>
            <Button
              variant="danger"
              size="compact"
              disabled={busy}
              onclick={() => void remove(card)}
            >
              {m.card_delete()}
            </Button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</SettingsGroup>

<style>
  .bar,
  .actions,
  .name,
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }

  .bar {
    justify-content: flex-end;
    padding: 10px 14px;
  }

  .editor {
    display: grid;
    gap: 12px;
    margin: 0 14px 12px;
    padding: 12px;
    border-radius: var(--radius-row);
    background: var(--color-fill);
  }

  .editor > .actions {
    justify-content: flex-end;
  }

  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    align-items: start;
    gap: 10px;
  }

  .pair {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }

  .meta,
  .empty,
  .error {
    margin: 0;
    color: var(--color-muted);
    font-size: var(--text-label);
  }

  .error {
    color: var(--color-danger);
  }

  .bar .error {
    flex: 1;
  }

  .empty {
    padding: 10px 14px 14px;
  }

  .list {
    display: grid;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .list > li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 14px;
    border-top: 1px solid var(--color-border);
  }

  .main {
    display: grid;
    gap: 4px;
    min-width: 0;
  }

  .name strong {
    color: var(--color-text);
    font-size: var(--text-body);
    font-weight: 500;
  }

  .digits {
    font-family: var(--font-mono);
  }
</style>
