<script lang="ts">
  import * as m from "$shared/i18n/messages";
  import { IS_WINDOWS } from "$shared/platform";
  import LazyView from "$shared/ui/LazyView";

  const loadBrowserMcpServer = () => import("../connections/BrowserMcpServer.svelte");
</script>

{#if IS_WINDOWS}<LazyView
    loader={loadBrowserMcpServer}
    loadingLabel={m.surface_loading()}
    failureLabel={m.surface_render_failed()}
    retryLabel={m.surface_retry()}
  >
    {#snippet children(View)}<View />{/snippet}
  </LazyView>{/if}
