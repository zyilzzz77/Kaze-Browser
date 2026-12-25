<script lang="ts">
  import { untrack } from "svelte";
  import { preferences } from "$domain/preferences";
  import * as m from "$shared/i18n/messages";
  import Field from "$shared/ui/Field";
  import PreferenceRow from "../PreferenceRow.svelte";
  import { PORT_MAX, PORT_MIN, portOf } from "../../lib/mcp-snippets";

  /** Saved with Enter or on leaving the field. What is typed stays the
   *  person's own until it is saved, whatever the server reports meanwhile. */
  let saved = $derived(preferences.value("mcp.port"));
  let draft = $state(untrack(() => preferences.value("mcp.port")));
  let editing = $state(false);
  let problem = $state<"invalid" | "failed" | null>(null);
  /** Asked for while another setting was being saved, which takes one at a time. */
  let due = $state(false);

  $effect(() => {
    const value = saved;
    if (!editing) draft = value;
  });
  $effect(() => {
    if (due && !preferences.saving()) untrack(() => void save());
  });

  async function save() {
    due = false;
    if (!editing) return;
    const submitted = draft;
    const port = portOf(submitted);
    if (port === null) {
      problem = "invalid";
      return;
    }
    if (preferences.saving()) {
      due = true;
      return;
    }
    if (port !== saved) await preferences.set("mcp.port", port);
    // Typed further while it was saved: that is the next draft.
    if (draft !== submitted) return;
    if (preferences.value("mcp.port") !== port) {
      problem = "failed";
      return;
    }
    problem = null;
    editing = false;
  }
</script>

<PreferenceRow id="mcp.port" preference="mcp.port">
  <form
    novalidate
    onsubmit={(event) => {
      event.preventDefault();
      void save();
    }}
  >
    <Field
      label={m.mcp_port()}
      labelHidden
      value={draft}
      inputmode="numeric"
      autocomplete="off"
      spellcheck={false}
      maxlength={5}
      error={problem === "invalid"
        ? m.mcp_port_invalid({ min: PORT_MIN, max: PORT_MAX })
        : problem === "failed"
          ? m.mcp_port_failed()
          : undefined}
      oninput={(event) => {
        editing = true;
        problem = null;
        draft = event.currentTarget.value;
      }}
      onblur={() => void save()}
    />
  </form>
</PreferenceRow>

<style>
  form {
    inline-size: 180px;
  }

  form :global(.ui-input) {
    font-variant-numeric: tabular-nums;
  }
</style>
