<script lang="ts">
  import { preferences } from "$domain/preferences";
  import { tabs } from "$domain/tabs";
  import * as m from "$shared/i18n/messages";
  import Select from "$shared/ui/Select";
  import PreferenceRow from "../PreferenceRow.svelte";

  /** The Spaces of the private window are no Space an agent can be given. */
  let spaces = $derived(tabs.profile()?.kind === "incognito" ? [] : tabs.spaces());
  let chosen = $derived(preferences.value("mcp.space"));
  let options = $derived([
    { value: "active", label: m.mcp_space_active() },
    ...spaces.map((space) => ({ value: space.id, label: space.name })),
    // Of another profile, or deleted since: said, not shown as nothing.
    ...(chosen === "active" || spaces.some((space) => space.id === chosen)
      ? []
      : [{ value: chosen, label: m.mcp_space_elsewhere() }]),
  ]);
</script>

<PreferenceRow id="mcp.space" preference="mcp.space">
  <Select
    label={m.mcp_space()}
    labelHidden
    value={chosen}
    disabled={preferences.saving()}
    {options}
    onchange={(value) => void preferences.set("mcp.space", value)}
  />
</PreferenceRow>
