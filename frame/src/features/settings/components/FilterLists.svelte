<script lang="ts">
  import * as m from "$shared/i18n/messages";
  import { preferences, type PreferenceKey } from "$domain/preferences";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import SettingsRow from "$shared/ui/SettingsRow";
  import Switch from "$shared/ui/Switch";

  const LISTS = [
    {
      key: "blocker.lists.regional",
      title: m.filter_lists_regional,
      help: m.filter_lists_regional_help,
    },
    {
      key: "blocker.lists.cookies",
      title: m.filter_lists_cookies,
      help: m.filter_lists_cookies_help,
    },
    {
      key: "blocker.lists.annoyances",
      title: m.filter_lists_annoyances,
      help: m.filter_lists_annoyances_help,
    },
  ] as const satisfies readonly { key: PreferenceKey; title: () => string; help: () => string }[];

  let failed = $state(false);

  async function choose(key: PreferenceKey, on: boolean) {
    failed = false;
    await preferences.set(key, String(on));
    // The switch shows what is stored, so it is back where it was as well.
    failed = preferences.value(key) !== String(on);
  }
</script>

<SettingsGroup title={m.filter_lists_title()} description={m.filter_lists_help()}>
  {#each LISTS as { key, title, help } (key)}
    <SettingsRow settingId={key} title={title()} description={help()}>
      <Switch
        label={title()}
        labelHidden
        checked={preferences.value(key) !== "false"}
        disabled={preferences.saving()}
        onchange={(on) => void choose(key, on)}
      />
    </SettingsRow>
  {/each}
  {#if failed}<p class="feedback" role="status">{m.settings_protection_change_failed()}</p>{/if}
</SettingsGroup>

<style>
  .feedback {
    margin: 12px 18px;
    color: var(--color-muted);
    font-size: var(--text-body);
  }
</style>
