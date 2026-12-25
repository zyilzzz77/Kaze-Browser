<script lang="ts">
  import { preferences } from "$domain/preferences";
  import * as m from "$shared/i18n/messages";
  import Button from "$shared/ui/Button";
  import Field from "$shared/ui/Field";
  import { isLocal, MAX_MCP_SITES, siteOf } from "../../lib/mcp-sites";
  import PreferenceControl from "../PreferenceControl.svelte";

  /** The sites whose network requests agents may see, beside this computer's own. */
  let draft = $state("");
  let problem = $state<"invalid" | "local" | "failed" | null>(null);
  let sites = $derived(preferences.value("mcp.devtools-sites").split("\n").filter(Boolean));

  async function save(next: string[]) {
    const value = next.join("\n");
    await preferences.set("mcp.devtools-sites", value);
    const saved = preferences.value("mcp.devtools-sites") === value;
    problem = saved ? null : "failed";
    return saved;
  }

  async function add() {
    const site = siteOf(draft);
    if (site === null || isLocal(site)) {
      problem = site === null ? "invalid" : "local";
      return;
    }
    if (sites.includes(site) || (await save([...sites, site]))) draft = "";
  }

  const PROBLEMS = {
    invalid: m.mcp_devtools_site_invalid,
    local: m.mcp_devtools_site_local,
    failed: m.mcp_devtools_site_failed,
  };
</script>

<div class="sites" data-setting="mcp.devtools-sites">
  <div>
    <h3>{m.mcp_devtools_sites()}</h3>
    <p>{m.mcp_devtools_sites_help()}</p>
  </div>
  <PreferenceControl preference="mcp.devtools-sites" label={m.mcp_devtools_sites()}>
    <form
      novalidate
      onsubmit={(event) => {
        event.preventDefault();
        void add();
      }}
    >
      <Field
        label={m.mcp_devtools_site()}
        labelHidden
        placeholder="staging.example.com"
        bind:value={draft}
        autocomplete="off"
        inputmode="url"
        spellcheck={false}
        maxlength={2048}
        error={problem ? PROBLEMS[problem]() : undefined}
        oninput={() => (problem = null)}
      />
      <Button
        type="submit"
        disabled={!draft.trim() || preferences.saving() || sites.length >= MAX_MCP_SITES}
      >
        {m.action_add()}
      </Button>
    </form>
    {#if sites.length > 0}
      <ul aria-label={m.mcp_devtools_sites()}>
        {#each sites as site (site)}
          <li>
            <span>{site}</span><Button
              variant="ghost"
              disabled={preferences.saving()}
              aria-label={`${m.action_remove()} ${site}`}
              onclick={() => void save(sites.filter((kept) => kept !== site))}
            >
              {m.action_remove()}
            </Button>
          </li>
        {/each}
      </ul>
    {/if}
  </PreferenceControl>
</div>

<style>
  .sites {
    position: relative;
    display: grid;
    gap: 12px;
    padding: 14px 18px;
  }

  /* Rows divide themselves from the row beside them, which this box is not:
     it draws the hairline on both of its sides. */
  .sites::before,
  .sites::after {
    content: "";
    position: absolute;
    inset-block-start: 0;
    inset-inline: 16px 0;
    height: 1px;
    background: var(--color-border);
  }

  .sites::after {
    inset-block: auto 0;
  }

  h3 {
    margin: 0;
    color: var(--color-text);
    font-size: var(--text-page-title);
    font-weight: 500;
    line-height: 19px;
  }

  p {
    margin: 2px 0 0;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.5;
  }

  form {
    display: flex;
    align-items: start;
    gap: 8px;
  }

  form :global(.ui-field) {
    flex: 1;
  }

  ul {
    margin: 0;
    padding: 0;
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
</style>
