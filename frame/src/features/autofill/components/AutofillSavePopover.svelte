<script lang="ts">
  import * as m from "$shared/i18n/messages";
  import { airspaceCut } from "$session/airspace.svelte";
  import Button from "$shared/ui/Button";
  import Checkbox from "$shared/ui/Checkbox";
  import Field from "$shared/ui/Field";
  import { autofill } from "../lib/autofill.svelte";

  let prompt = $derived(autofill.prompt());
  let open = $derived(prompt !== null && prompt.visible);

  let usernameDraft = $state("");
  let nicknameDraft = $state("");
  let virtual = $state(false);
  // Off for every card: its code is kept only where that is asked for.
  let saveCode = $state(false);
  let showMaskedPreview = $state(false);
  let busy = $state(false);
  let boundKey = "";

  $effect(() => {
    const p = prompt;
    if (!p) {
      boundKey = "";
      showMaskedPreview = false;
      return;
    }
    const key = `${p.kind}:${p.origin}:${p.username}:${p.card_last4}`;
    if (key !== boundKey) {
      boundKey = key;
      usernameDraft = p.username;
      nicknameDraft = p.nickname;
      virtual = p.card_kind === "virtual";
      saveCode = false;
      showMaskedPreview = false;
    }
  });

  let isPassword = $derived(prompt?.kind === "save_password" || prompt?.kind === "update_password");
  let isUpdate = $derived(prompt?.kind === "update_password" || prompt?.kind === "update_card");
  let title = $derived.by(() => {
    if (!prompt) return "";
    if (prompt.kind === "save_password") {
      return m.autofill_save_password_title({ host: prompt.host });
    }
    if (prompt.kind === "update_password") {
      return m.autofill_update_password_title({ host: prompt.host });
    }
    const card = { brand: prompt.card_brand, last4: prompt.card_last4 };
    return prompt.kind === "update_card"
      ? m.autofill_update_card_title(card)
      : m.autofill_save_card_title(card);
  });

  function onKeydown(event: KeyboardEvent) {
    if (!open || event.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      void autofill.dismissPrompt();
    }
  }

  async function accept(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !prompt) return;
    busy = true;
    try {
      await autofill.acceptPrompt(
        isPassword
          ? { username: usernameDraft.trim(), nickname: null, card_kind: null, save_code: false }
          : {
              username: null,
              nickname: nicknameDraft.trim(),
              // Told only when it was changed: a debit card stays one.
              card_kind:
                virtual === (prompt.card_kind === "virtual")
                  ? null
                  : virtual
                    ? "virtual"
                    : "credit",
              save_code: saveCode,
            },
      );
    } finally {
      busy = false;
    }
  }
</script>

<svelte:window onkeydowncapture={onKeydown} />

{#if open && prompt}
  <div
    class="autofill-save-popover"
    role="dialog"
    aria-label={title}
    data-airspace-key="autofill-save"
    use:airspaceCut={{ key: "autofill-save", active: open, radius: 18 }}
  >
    <form class="save-form" onsubmit={(e) => void accept(e)}>
      <header class="save-head">
        <h3>{title}</h3>
      </header>

      {#if isPassword}
        <Field
          label={m.page_request_sign_in_username()}
          autocomplete="off"
          spellcheck={false}
          bind:value={usernameDraft}
        />
        <div class="password-preview">
          <span class="preview-label">{m.page_request_sign_in_password()}</span>
          <div class="preview-row">
            <span class="preview-dots">
              {showMaskedPreview
                ? `(${prompt.password_length} characters — encrypted on save)`
                : "•".repeat(Math.min(16, Math.max(6, prompt.password_length)))}
            </span>
            <Button
              variant="ghost"
              size="compact"
              onclick={() => {
                showMaskedPreview = !showMaskedPreview;
              }}
            >
              {showMaskedPreview ? "Hide" : "Info"}
            </Button>
          </div>
        </div>
      {:else}
        <div class="card-summary">
          <strong>{prompt.card_brand} •••• {prompt.card_last4}</strong>
          <span>
            {#if prompt.cardholder_name}{prompt.cardholder_name} ·
            {/if}
            {String(prompt.exp_month).padStart(2, "0")}/{String(prompt.exp_year).slice(-2)}
          </span>
        </div>
        <Field
          label="Nickname (optional)"
          placeholder="Personal, Work…"
          maxlength={64}
          autocomplete="off"
          bind:value={nicknameDraft}
        />
        <Checkbox
          checked={virtual}
          label={m.card_kind_virtual()}
          onchange={(checked) => (virtual = checked)}
        />
        {#if prompt.has_code}
          <Checkbox
            checked={saveCode}
            label={m.card_save_code_too()}
            onchange={(checked) => (saveCode = checked)}
          />
        {/if}
      {/if}

      <div class="save-actions">
        <Button type="submit" variant="primary" pending={busy}>
          {isUpdate ? m.autofill_action_update() : m.autofill_action_save()}
        </Button>
        <Button variant="secondary" disabled={busy} onclick={() => void autofill.dismissPrompt()}>
          {isUpdate ? m.autofill_action_keep_old() : m.autofill_action_not_now()}
        </Button>
        {#if !isUpdate}
          <Button variant="ghost" disabled={busy} onclick={() => void autofill.neverForSite()}>
            {m.autofill_action_never()}
          </Button>
        {/if}
      </div>
    </form>
  </div>
{/if}

<style>
  .autofill-save-popover {
    position: fixed;
    top: 52px;
    right: 16px;

    /* Over a link preview's card, and the suggestions of the same form. */
    z-index: 61;
    width: min(336px, calc(100vw - 24px));
    padding: 14px;
    border-radius: var(--radius-card);
    background: var(--color-surface);
    color: var(--color-text);
    box-shadow: var(--shadow-menu);
  }

  .save-form {
    display: grid;
    gap: 10px;
  }

  .save-head h3 {
    margin: 0;
    font-size: var(--text-page-title);
    font-weight: 600;
    color: var(--color-text);
  }

  .password-preview {
    display: grid;
    gap: 4px;
  }

  .preview-label {
    font-size: var(--text-label);
    color: var(--color-muted);
  }

  .preview-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 4px 10px;
    border-radius: var(--radius-field);
    background: var(--color-field);
  }

  .preview-dots {
    font-family: var(--font-mono);
    font-size: var(--text-label);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .card-summary {
    display: grid;
    gap: 2px;
    padding: 8px 10px;
    border-radius: var(--radius-row);
    background: var(--color-fill);
    font-size: var(--text-body);
  }

  .card-summary span {
    font-size: var(--text-label);
    color: var(--color-muted);
  }

  .save-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding-top: 2px;
  }
</style>
