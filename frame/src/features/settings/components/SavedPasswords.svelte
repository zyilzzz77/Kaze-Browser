<script lang="ts">
  import { onDestroy, tick } from "svelte";
  import {
    Add01Icon,
    Cancel01Icon,
    ComputerTerminal01Icon,
    Copy01Icon,
    Delete02Icon,
    PencilEdit02Icon,
    Search01Icon,
    ViewIcon,
    ViewOffSlashIcon,
  } from "@hugeicons/core-free-icons";
  import { favicons } from "$domain/favicons";
  import * as notices from "$session/notice.svelte";
  import * as m from "$shared/i18n/messages";
  import { commands, type SavedLoginView } from "$shared/ipc/bindings";
  import Button from "$shared/ui/Button";
  import FavIcon from "$shared/ui/FavIcon";
  import Field from "$shared/ui/Field";
  import Icon from "$shared/ui/Icon";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import { groupLogins, initialOf, isMachine, searchLogins } from "../lib/saved-logins";
  import VaultAction from "./VaultAction.svelte";

  // Importing and exporting are rare, and not worth the page's weight.
  const loadTransfer = () => import("./PasswordTransfer.svelte");

  let {
    logins,
    space,
    disabled = false,
    loading = false,
    onchanged,
  }: {
    logins: SavedLoginView[];
    /** The Space whose vault is meant. */
    space: string | null;
    disabled?: boolean;
    loading?: boolean;
    onchanged: () => void;
  } = $props();

  /** How long a password stays readable once shown, and a tick once copied. */
  const SHOWN_MS = 20_000;
  const COPIED_MS = 1500;

  let search = $state("");
  let searchField = $state<HTMLInputElement>();
  let found = $derived(searchLogins(logins, search));
  let groups = $derived(groupLogins(found));
  let count = $derived(
    search.trim() === ""
      ? String(logins.length)
      : m.vault_count_found({ found: found.length, total: logins.length }),
  );

  let busy = $state(false);
  let error = $state<string | null>(null);
  /** Said aloud only: the tick says it to the eye. */
  let said = $state("");

  let shown = $state.raw<{ id: string; password: string } | null>(null);
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  /** Grows with every hiding, so an answer that comes after one shows nothing. */
  let hidings = 0;
  function hide() {
    hidings += 1;
    clearTimeout(hideTimer);
    shown = null;
  }

  let copied = $state<string | null>(null);
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;
  function tickOff(what: string, words: string) {
    clearTimeout(copiedTimer);
    copied = what;
    said = words;
    copiedTimer = setTimeout(() => {
      copied = null;
      said = "";
    }, COPIED_MS);
  }

  let editing = $state.raw<SavedLoginView | "new" | null>(null);
  let editor = $state<HTMLFormElement>();
  let origin = $state("");
  let username = $state("");
  let password = $state("");

  onDestroy(() => {
    hide();
    clearTimeout(copiedTimer);
    password = "";
  });
  // Another vault, or this one read again: nothing of the last stays on show.
  $effect(() => {
    void logins;
    void space;
    return hide;
  });

  async function edit(login: SavedLoginView | "new") {
    hide();
    error = null;
    editing = login;
    origin = login === "new" ? "" : login.origin;
    username = login === "new" ? "" : login.username;
    password = "";
    await tick();
    editor?.querySelector("input")?.focus();
  }

  function close() {
    editing = null;
    password = "";
    error = null;
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (busy || editing === null) return;
    busy = true;
    error = null;
    try {
      const answer = await commands.autofillLoginSave({
        id: editing === "new" ? null : editing.id,
        space_id: space,
        origin: origin.trim(),
        username: username.trim(),
        password,
      });
      if (!answer.ok) {
        error = answer.error ?? m.vault_save_failed();
        return;
      }
      close();
      notices.show(m.vault_password_saved(), "data");
      onchanged();
    } catch {
      error = m.vault_save_failed();
    } finally {
      busy = false;
    }
  }

  const plain = (id: string) => commands.autofillLoginReveal(id, space).catch(() => null);

  async function reveal(id: string) {
    const showing = shown?.id === id;
    hide();
    if (showing) return;
    error = null;
    const asked = hidings;
    const answer = await plain(id);
    if (asked !== hidings) return;
    if (answer === null) {
      error = m.vault_decrypt_failed();
      return;
    }
    shown = { id, password: answer };
    hideTimer = setTimeout(hide, SHOWN_MS);
  }

  async function write(text: string, what: string, words: string) {
    try {
      await navigator.clipboard.writeText(text);
      error = null;
      tickOff(what, words);
    } catch {
      error = m.vault_copy_failed();
    }
  }

  const copyUsername = (login: SavedLoginView) =>
    write(login.username, `${login.id}:username`, m.vault_username_copied());

  async function copyPassword(id: string) {
    const answer = await plain(id);
    if (answer === null) error = m.vault_decrypt_failed();
    else await write(answer, `${id}:password`, m.vault_password_copied());
  }

  async function remove(login: SavedLoginView) {
    if (busy) return;
    busy = true;
    hide();
    error = null;
    try {
      await commands.autofillLoginDelete(login.id, space);
      if (editing !== "new" && editing?.id === login.id) close();
      onchanged();
    } catch {
      error = m.vault_delete_failed();
    } finally {
      busy = false;
    }
  }

  function clearSearch() {
    search = "";
    searchField?.focus();
  }
</script>

<svelte:window onblur={hide} />

{#snippet mark(site: string, address: string, size: number)}
  {@const icon = favicons.forPage(address)}
  {#if icon}<FavIcon image={icon.image} tone={icon.tone} {size} />
  {:else if isMachine(site)}<Icon icon={ComputerTerminal01Icon} {size} />
  {:else}{initialOf(site)}{/if}
{/snippet}

{#snippet form()}
  <form class="editor" bind:this={editor} onsubmit={(event) => void save(event)}>
    <div class="fields">
      <Field
        label={m.vault_field_site()}
        placeholder="https://example.com"
        autocomplete="off"
        spellcheck={false}
        bind:value={origin}
      />
      <Field
        label={m.vault_field_username()}
        placeholder="alice@example.com"
        autocomplete="off"
        spellcheck={false}
        bind:value={username}
      />
      <Field
        label={m.vault_field_password()}
        type="password"
        autocomplete="new-password"
        bind:value={password}
      />
    </div>
    {#if error}<p class="problem" role="alert">{error}</p>{/if}
    <div class="decide">
      <Button variant="ghost" disabled={busy} onclick={close}>{m.action_cancel()}</Button>
      <Button type="submit" variant="primary" pending={busy}>{m.vault_save()}</Button>
    </div>
  </form>
{/snippet}

{#snippet row(login: SavedLoginView, site: string | null, mixed: boolean)}
  {@const password = shown?.id === login.id ? shown.password : null}
  {#if editing !== "new" && editing?.id === login.id}
    <li class="editing">{@render form()}</li>
  {:else}
    <li class="vault-row">
      <span class="badge" aria-hidden="true">
        {#if site !== null}{@render mark(site, login.origin, 16)}
        {:else}{initialOf(login.username) || "–"}{/if}
      </span>
      <div class="who">
        {#if site !== null}<strong class="line">{login.host}</strong>{/if}
        <span class="name">
          <span
            class={["line", site === null ? "lead" : "minor"]}
            data-none={login.username === "" || undefined}
          >
            {login.username || m.vault_no_username()}
          </span>
          {#if login.username}
            <VaultAction
              icon={Copy01Icon}
              label={m.vault_copy_username()}
              done={copied === `${login.id}:username`}
              onclick={() => void copyUsername(login)}
            />
          {/if}
        </span>
        {#if site === null && mixed}<span class="line minor">{login.origin}</span>{/if}
      </div>
      <div class="secret">
        <code class="line" data-shown={password !== null || undefined}>
          {password ?? "••••••••••••"}
        </code>
        <VaultAction
          icon={password === null ? ViewIcon : ViewOffSlashIcon}
          label={password === null ? m.vault_reveal_password() : m.vault_hide_password()}
          pressed={password !== null}
          onclick={() => void reveal(login.id)}
        />
        <VaultAction
          icon={Copy01Icon}
          label={m.vault_copy_password()}
          done={copied === `${login.id}:password`}
          onclick={() => void copyPassword(login.id)}
        />
      </div>
      <div class="acts">
        <VaultAction
          icon={PencilEdit02Icon}
          label={m.vault_edit_password()}
          onclick={() => void edit(login)}
        />
        <VaultAction
          icon={Delete02Icon}
          label={m.vault_delete_password()}
          danger
          disabled={busy}
          onclick={() => void remove(login)}
        />
      </div>
    </li>
  {/if}
{/snippet}

<SettingsGroup title={m.autofill_group_passwords()} {count}>
  {#snippet actions()}
    <span class="more">
      {#await loadTransfer() then { default: PasswordTransfer }}
        <PasswordTransfer
          {space}
          disabled={disabled || loading}
          canExport={logins.length > 0}
          onproblem={(problem) => (error = problem)}
          onimported={onchanged}
        />
      {/await}
    </span>
    <Button variant="primary" disabled={disabled || loading} onclick={() => void edit("new")}>
      <Icon icon={Add01Icon} size={14} />{m.vault_add_password()}
    </Button>
  {/snippet}

  <div class="saved-passwords">
    <label class="search">
      <Icon icon={Search01Icon} size={15} />
      <input
        bind:this={searchField}
        type="search"
        aria-label={m.vault_search()}
        placeholder={m.vault_search_placeholder()}
        autocomplete="off"
        spellcheck="false"
        bind:value={search}
        onkeydown={(event) => {
          if (event.key !== "Escape" || search === "") return;
          event.preventDefault();
          event.stopPropagation();
          clearSearch();
        }}
      />
      <button
        type="button"
        class="clear"
        aria-label={m.vault_search_clear()}
        title={m.vault_search_clear()}
        hidden={search === ""}
        onclick={clearSearch}
      >
        <Icon icon={Cancel01Icon} size={13} />
      </button>
    </label>

    {#if error && editing === null}<p class="problem alone" role="alert">{error}</p>{/if}
    {#if editing === "new"}<div class="editing">{@render form()}</div>{/if}

    {#if groups.length === 0}
      <p class="empty">
        {#if loading && logins.length === 0}{m.surface_loading()}
        {:else if logins.length === 0}
          <strong>{m.vault_empty()}</strong>{m.vault_empty_help()}
        {:else}<strong>{m.vault_no_match()}</strong>{m.vault_no_match_help()}{/if}
      </p>
    {:else}
      <ul class="groups">
        {#each groups as { site, logins: own, mixed } (site)}
          {#if own.length === 1}
            {@render row(own[0]!, site, false)}
          {:else}
            <li class="group">
              <h3>
                <span class="small-mark" aria-hidden="true">
                  {@render mark(site, own[0]!.origin, 14)}
                </span>
                <span class="line">{site}</span>
                <span class="number">{own.length}</span>
              </h3>
              <ul aria-label={site}>
                {#each own as login (login.id)}{@render row(login, null, mixed)}{/each}
              </ul>
            </li>
          {/if}
        {/each}
      </ul>
    {/if}
    <p class="sr-only" role="status">{said}</p>
  </div>
</SettingsGroup>

<style>
  .saved-passwords {
    --badge: 28px;
    --gap: 12px;
    --side: 16px;

    /* Where every row's words begin, and so its dividers. */
    --text-start: calc(var(--side) + var(--badge) + var(--gap));

    container-type: inline-size;
  }

  /* Kept for the menu's button while it loads. */
  .more {
    display: flex;
    width: var(--control-height);
    height: var(--control-height);
  }

  /* The search is the card's own top row rather than a field set into it. */
  .search {
    display: flex;
    align-items: center;
    gap: calc(var(--gap) + 7px);
    min-height: 44px;
    padding-inline: calc(var(--side) + 6px) 12px;
    border-bottom: 1px solid var(--color-border);
    color: var(--color-faint);
    transition: background-color var(--motion-instant) var(--ease-smooth);
  }

  .search:focus-within {
    background: var(--color-fill);
    color: var(--color-muted);
  }

  .search input {
    flex: 1;
    min-width: 0;
    height: 44px;
    padding: 0;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-body);
    text-overflow: ellipsis;
    /* stylelint-disable-next-line property-no-vendor-prefix */
    -webkit-user-select: text;
    user-select: text;
  }

  .search input::placeholder {
    color: var(--color-faint);
  }

  .search input::-webkit-search-cancel-button {
    appearance: none;
  }

  .clear {
    display: grid;
    flex: none;
    place-items: center;
    width: 26px;
    height: 26px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-inset);
    background: transparent;
    color: var(--color-muted);
    cursor: default;
  }

  .clear[hidden] {
    display: grid;
    visibility: hidden;
  }

  .clear:hover {
    background: var(--color-fill-hover);
    color: var(--color-text);
  }

  .clear:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -2px;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .groups {
    padding-block: 4px;
  }

  /* One set of tracks for every row, so their controls stand in columns. */
  .vault-row {
    position: relative;
    display: grid;
    grid-template-columns: var(--badge) minmax(0, 1.35fr) minmax(0, 1fr) auto;
    align-items: center;
    column-gap: var(--gap);
    min-height: 52px;
    padding: 6px 12px 6px var(--side);
    transition: background-color var(--motion-instant) var(--ease-smooth);
  }

  .group .vault-row {
    min-height: 42px;
    padding-block: 4px;
  }

  .vault-row:is(:hover, :focus-within) {
    background: var(--row-hover);
  }

  /* From where the words begin to the card's edge. */
  .groups > li + li::before,
  .group li + li::before {
    content: "";
    position: absolute;
    inset-inline: var(--text-start) 0;
    top: 0;
    height: 1px;
    background: var(--color-border);
  }

  .group,
  .editing {
    position: relative;
  }

  h3 {
    display: flex;
    align-items: center;
    gap: calc(var(--gap) + 7px);
    margin: 0;
    padding: 12px 16px 4px calc(var(--side) + 7px);
    color: var(--color-muted);
    font-size: var(--text-label);
    font-weight: 500;
    line-height: 16px;
  }

  .small-mark {
    display: grid;
    flex: none;
    place-items: center;
    width: 14px;
    height: 14px;
  }

  .number {
    flex: none;
    margin-inline-start: calc(-1 * var(--gap));
    color: var(--color-faint);
    font-variant-numeric: tabular-nums;
  }

  .badge {
    display: grid;
    place-items: center;
    width: var(--badge);
    height: var(--badge);
    border-radius: var(--radius-inset);
    background: var(--color-fill);
    color: var(--color-muted);
    font-size: var(--text-label);
    font-weight: 600;
  }

  .who {
    display: grid;
    min-width: 0;
  }

  .line {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .who > strong,
  .lead {
    color: var(--color-text);
    font-size: var(--text-body);
    font-weight: 500;
    line-height: 18px;
  }

  .minor {
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 16px;
  }

  .line[data-none] {
    color: var(--color-faint);
    font-style: italic;
    font-weight: 400;
  }

  /* The copy button is taller than the line it stands on, and adds nothing to
     the row by it. */
  .name {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    height: 18px;
  }

  .secret,
  .acts {
    display: flex;
    align-items: center;
    min-width: 0;
  }

  code {
    flex: 1;
    margin-inline-end: 6px;
    color: var(--color-faint);
    font-family: var(--font-mono);
    font-size: var(--text-label);
    line-height: 18px;
  }

  code[data-shown] {
    color: var(--color-text);
    /* stylelint-disable-next-line property-no-vendor-prefix */
    -webkit-user-select: text;
    user-select: text;
  }

  .editor {
    display: grid;
    gap: 12px;
    padding: 14px var(--side);
    background: var(--color-fill);
  }

  .fields {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    align-items: start;
    gap: 10px;
  }

  .decide {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .problem {
    margin: 0;
    color: var(--color-danger);
    font-size: var(--text-label);
  }

  .problem.alone {
    padding: 10px var(--side);
    border-bottom: 1px solid var(--color-border);
  }

  .empty {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 28px var(--side);
    color: var(--color-muted);
    font-size: var(--text-label);
    text-align: center;
  }

  .empty strong {
    color: var(--color-text);
    font-size: var(--text-body);
    font-weight: 500;
  }

  /* Too narrow for three columns, the password goes under who it is for. */
  @container (width < 480px) {
    .vault-row {
      grid-template-columns: var(--badge) minmax(0, 1fr) auto;
      row-gap: 2px;
    }

    .secret {
      grid-row: 2;
      grid-column: 2 / -1;
    }

    .acts {
      grid-row: 1;
      grid-column: 3;
    }
  }
</style>
