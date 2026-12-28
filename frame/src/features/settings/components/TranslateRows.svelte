<script lang="ts">
  import { onMount } from "svelte";
  import { preferences } from "$domain/preferences";
  import { normalizeSite } from "$domain/time";
  import { languageName } from "$shared/lib/language-name";
  import * as m from "$shared/i18n/messages";
  import { getLocale } from "$shared/i18n/runtime";
  import {
    commands,
    type TranslateServiceInput,
    type TranslateServiceRefusal,
    type TranslateServiceView,
  } from "$shared/ipc/bindings";
  import { languages } from "$shared/lib/locale.svelte";
  import Button from "$shared/ui/Button";
  import Field from "$shared/ui/Field";
  import Select from "$shared/ui/Select";
  import SettingsRow from "$shared/ui/SettingsRow";
  import { fields } from "../lib/catalog";
  import PreferenceRow from "./PreferenceRow.svelte";
  import PreferenceSwitch from "./PreferenceSwitch.svelte";

  const LANGUAGES = "translate.never-languages";
  const SITES = "translate.never-sites";
  const MOST_SITES = 256;

  let service = $state.raw<TranslateServiceView | null>(null);
  let unavailable = $state(false);
  let busy = $state(false);
  let refusal = $state<TranslateServiceRefusal | "unreachable" | null>(null);
  let key = $state("");
  // Each follows its own stored value until typed over; an answer that
  // changes nothing leaves what is being typed alone.
  let savedAddress = $derived(
    (service?.provider === "libre" ? service.libre_url : service?.ollama_url) ?? "",
  );
  let address = $derived(savedAddress);
  let savedModel = $derived(service?.ollama_model ?? "");
  let model = $derived(savedModel);
  let keyed = $derived(service?.provider === "deepl" || service?.provider === "libre");
  let keySaved = $derived(
    service?.provider === "deepl" ? service.deepl_key_saved : (service?.libre_key_saved ?? false),
  );

  async function load() {
    service = await commands.translateServiceGet().catch(() => null);
    unavailable = service === null;
  }
  onMount(() => void load());

  /** Saves what changed over what is stored. A key left out stays as it is. */
  async function save(change: Partial<TranslateServiceInput>) {
    if (!service || busy) return false;
    busy = true;
    refusal = null;
    const { provider, libre_url, ollama_url, ollama_model } = service;
    const reply = await commands
      .translateServiceSet({
        provider,
        libre_url,
        ollama_url,
        ollama_model,
        deepl_key: null,
        keep_deepl_key: true,
        libre_key: null,
        keep_libre_key: true,
        ...change,
      })
      .catch(() => null);
    busy = false;
    if (!reply) {
      refusal = "unreachable";
      return false;
    }
    service = reply.service;
    refusal = reply.refusal;
    return refusal === null;
  }

  async function choose(provider: string) {
    key = "";
    await save({ provider });
  }

  async function saveKey(event: SubmitEvent) {
    event.preventDefault();
    const typed = key.trim();
    if (!typed) return;
    const own =
      service?.provider === "deepl" ? { deepl_key: typed } : ({ libre_key: typed } as const);
    if (await save(own)) key = "";
  }

  const forgetKey = () =>
    save(service?.provider === "deepl" ? { keep_deepl_key: false } : { keep_libre_key: false });

  async function saveAddress(event: SubmitEvent) {
    event.preventDefault();
    const typed = address.trim();
    await save(service?.provider === "libre" ? { libre_url: typed } : { ollama_url: typed });
  }

  async function saveModel(event: SubmitEvent) {
    event.preventDefault();
    await save({ ollama_model: model.trim() });
  }

  const own = (tag: string) => languageName(tag, tag);
  const shown = (tag: string) => languageName(tag, getLocale());
  const targets = $derived([
    { value: "system", label: m.translate_target_system() },
    ...languages()
      .map((tag) => ({ value: tag, label: own(tag) }))
      .sort((a, b) => a.label.localeCompare(b.label)),
  ]);

  const listed = (name: typeof LANGUAGES | typeof SITES) =>
    preferences.value(name).split("\n").filter(Boolean);
  let neverLanguages = $derived(listed(LANGUAGES));
  let neverSites = $derived(listed(SITES));
  let addable = $derived([
    { value: "", label: m.translate_never_add_language() },
    ...languages()
      .filter((tag) => !neverLanguages.includes(tag))
      .map((tag) => ({ value: tag, label: shown(tag) }))
      .sort((a, b) => a.label.localeCompare(b.label)),
  ]);
  let picked = $state("");
  let site = $state("");
  let invalidSite = $state(false);

  const keep = (name: typeof LANGUAGES | typeof SITES, list: string[]) =>
    preferences.set(name, list.join("\n"));

  async function addLanguage(tag: string) {
    if (tag) await keep(LANGUAGES, [...neverLanguages, tag]);
    picked = "";
  }

  async function addSite(event: SubmitEvent) {
    event.preventDefault();
    const normal = normalizeSite(site);
    invalidSite = normal === null;
    if (normal === null) return;
    if (!neverSites.includes(normal)) {
      await keep(SITES, [...neverSites, normal]);
      if (preferences.saveFailed()) return;
    }
    site = "";
  }
</script>

{#snippet entries(name: typeof LANGUAGES | typeof SITES, list: string[], label: string)}
  {#if list.length > 0}
    <ul aria-label={label}>
      {#each list as entry (entry)}
        {@const text = name === LANGUAGES ? shown(entry) : entry}
        <li>
          <span>{text}</span>
          <Button
            variant="ghost"
            disabled={preferences.saving()}
            aria-label={`${m.action_remove()} ${text}`}
            onclick={() =>
              void keep(
                name,
                list.filter((kept) => kept !== entry),
              )}
          >
            {m.action_remove()}
          </Button>
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

<PreferenceSwitch id="languages.translate" preference="translate.offer" />
<PreferenceRow id="languages.translate-target" preference="translate.target">
  <Select
    label={fields["languages.translate-target"].label()}
    labelHidden
    options={targets}
    value={preferences.value("translate.target")}
    disabled={preferences.saving()}
    onchange={(value) => void preferences.set("translate.target", value)}
  />
</PreferenceRow>
<SettingsRow
  settingId="languages.translate-service"
  title={m.translate_service_title()}
  description={service?.provider === "ollama"
    ? m.translate_service_help_ollama()
    : m.translate_service_help()}
>
  {#if service}
    <Select
      label={m.translate_service_title()}
      labelHidden
      disabled={busy}
      value={service.provider}
      options={[
        { value: "google", label: "Google" },
        { value: "deepl", label: "DeepL" },
        { value: "libre", label: "LibreTranslate" },
        { value: "ollama", label: "Ollama" },
      ]}
      onchange={(value) => void choose(value)}
    />
  {:else if unavailable}
    <Button variant="ghost" onclick={() => void load()}>{m.surface_retry()}</Button>
  {/if}
</SettingsRow>
{#if service && (service.provider === "libre" || service.provider === "ollama")}
  <SettingsRow
    title={m.translate_address_title()}
    description={service.provider === "libre"
      ? m.translate_address_help_libre()
      : m.translate_address_help_ollama()}
  >
    <form onsubmit={saveAddress}>
      <Field
        label={m.translate_address_title()}
        labelHidden
        bind:value={address}
        autocomplete="off"
        spellcheck={false}
        maxlength={2048}
        placeholder={service.provider === "libre"
          ? "https://translate.example.com"
          : "http://127.0.0.1:11434"}
        error={refusal === "address" ? m.translate_address_invalid() : undefined}
      />
      <Button type="submit" disabled={busy || address.trim() === savedAddress}>
        {m.search_save()}
      </Button>
    </form>
  </SettingsRow>
{/if}
{#if service?.provider === "ollama"}
  <SettingsRow title={m.translate_model_title()} description={m.translate_model_help()}>
    <form onsubmit={saveModel}>
      <Field
        label={m.translate_model_title()}
        labelHidden
        bind:value={model}
        autocomplete="off"
        spellcheck={false}
        maxlength={128}
        placeholder="gemma3"
        error={refusal === "model" ? m.translate_model_invalid() : undefined}
      />
      <Button type="submit" disabled={busy || model.trim() === savedModel}>
        {m.search_save()}
      </Button>
    </form>
  </SettingsRow>
{/if}
{#if service && keyed}
  <SettingsRow
    title={m.translate_key_title()}
    description={keySaved
      ? m.translate_key_stored()
      : service.provider === "libre"
        ? m.translate_key_help_libre()
        : m.translate_key_help_deepl()}
  >
    <form onsubmit={saveKey}>
      <Field
        label={m.translate_key_title()}
        labelHidden
        type="password"
        bind:value={key}
        autocomplete="off"
        spellcheck={false}
        maxlength={512}
        placeholder={keySaved ? "••••••••" : ""}
        error={refusal === "key" ? m.translate_key_invalid() : undefined}
      />
      <Button type="submit" disabled={busy || !key.trim()}>{m.search_save()}</Button>
      {#if keySaved}<Button variant="ghost" disabled={busy} onclick={() => void forgetKey()}>
          {m.action_remove()}
        </Button>{/if}
    </form>
  </SettingsRow>
{/if}
{#if refusal === "store" || refusal === "unreachable"}
  <p class="failed" role="alert">{m.translate_service_failed()}</p>
{/if}
<PreferenceRow id="languages.translate-never" preference={LANGUAGES}>
  <Select
    label={m.translate_never_add_language()}
    labelHidden
    options={addable}
    bind:value={picked}
    disabled={preferences.saving()}
    onchange={(tag) => void addLanguage(tag)}
  />
</PreferenceRow>
{@render entries(LANGUAGES, neverLanguages, m.translate_never_languages_title())}
<SettingsRow title={m.translate_never_sites_title()} description={m.translate_never_sites_help()}>
  <form onsubmit={addSite}>
    <Field
      label={m.translate_never_sites_title()}
      labelHidden
      bind:value={site}
      autocomplete="off"
      inputmode="url"
      maxlength={2048}
      placeholder="example.com"
      error={invalidSite ? m.field_invalid_url() : undefined}
    />
    <Button
      type="submit"
      disabled={!site.trim() || preferences.saving() || neverSites.length >= MOST_SITES}
    >
      {m.action_add()}
    </Button>
  </form>
</SettingsRow>
{@render entries(SITES, neverSites, m.translate_never_sites_title())}

<style>
  form {
    display: flex;
    align-items: start;
    gap: 8px;
    min-inline-size: 0;
  }

  ul {
    margin: 0;
    padding: 0 18px 10px;
    list-style: none;
  }

  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    min-block-size: 36px;
  }

  span {
    overflow: hidden;
    font-size: var(--text-body);
    text-overflow: ellipsis;
  }

  .failed {
    margin: 0;
    padding: 0 18px 12px;
    color: var(--color-danger);
    font-size: var(--text-caption);
  }
</style>
