<script lang="ts">
  import { TranslateIcon } from "@hugeicons/core-free-icons";
  import { surface as browserPage } from "$domain/surface";
  import { tabs } from "$domain/tabs";
  import * as m from "$shared/i18n/messages";
  import IconButton from "$shared/ui/IconButton";
  import { translateMenu } from "../lib/menu.svelte";
  import { translate } from "../lib/translate.svelte";

  /** In the address bar while the page in front can be translated or is. */
  let page = $derived(
    browserPage.currentPage() === null && tabs.profile()?.kind !== "incognito"
      ? translate.page(tabs.activeTab()?.id)
      : undefined,
  );
</script>

<!-- It stays a button while the page is worked on: its panel ends the work. -->
{#if page}
  <IconButton
    icon={TranslateIcon}
    class="translate-trigger"
    label={page.state === "working" ? m.translate_working() : m.translate_button()}
    buttonSize={26}
    size={15}
    active={page.state === "translated" || page.state === "partial"}
    haspopup="dialog"
    expanded={translateMenu.open}
    onclick={(event) => translateMenu.toggle(event.currentTarget as HTMLElement)}
  />
{/if}
