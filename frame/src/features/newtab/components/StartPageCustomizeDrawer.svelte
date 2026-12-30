<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import {
    commands,
    type CatalogThemeItem,
    type GallerySourceWarning,
    type StartPageThemeView,
    type UnifiedSourceCounts,
    type UnifiedWallpaperItem,
    type WeatherLocation,
  } from "$shared/ipc/bindings";
  import { preferences } from "$domain/preferences";
  import { airspaceCut } from "$session/airspace.svelte";
  import { createPresence } from "$shared/lib/presence.svelte";
  import SegmentedControl from "$shared/ui/SegmentedControl";
  import Switch from "$shared/ui/Switch";
  import * as m from "$shared/i18n/messages";
  import {
    sanitizeHeroText,
    serializeLocation,
    startpageBgUrl,
    startpageThumbUrl,
    type HeroFont,
    type StartPagePreview,
    type TempUnit,
    type WeatherGlass,
    type WeatherSize,
  } from "../lib/weather";

  let {
    preview = null,
    closing = false,
    onpreview,
    onclose,
    onthemechange,
    onweatherlocation,
    onopensettings,
  }: {
    preview?: StartPagePreview;
    closing?: boolean;
    onpreview: (next: StartPagePreview) => void;
    onclose: () => void;
    onthemechange: (theme: StartPageThemeView) => void;
    onweatherlocation: (loc: WeatherLocation) => void;
    onopensettings?: () => void;
  } = $props();

  type MainTab = "themes" | "gallery" | "layout" | "weather";
  type GallerySource = "all" | "anime_japan" | "webp" | "gif" | "wallhaven" | "bing" | "local";

  let activeTab = $state<MainTab>("themes");
  let pickingFile = $state(false);
  let applyingPreview = $state(false);
  let appliedNotice = $state(false);
  let applyGen = 0;

  // Tab-scoped errors (Gallery/Bing error NEVER appears on Themes/Layout/Weather!)
  let themeError = $state("");
  let galleryError = $state("");
  let galleryWarnings = $state<GallerySourceWarning[]>([]);
  let dismissedWarnings = $state<Record<string, boolean>>({});

  // Built-in + installed addons
  let installedThemes = $state<StartPageThemeView[]>([]);
  // 844 MIT Catalog state
  let catalogQuery = $state("");
  let catalogSource = $state("all");
  let catalogScene = $state("all");
  let catalogFavOnly = $state(false);
  let catalogPage = $state(0);
  let catalogItems = $state<CatalogThemeItem[]>([]);
  let catalogTotal = $state(0);
  let catalogHasMore = $state(false);
  let catalogLoading = $state(false);

  // Unified Cross-Source Gallery state (STRICTLY lazy — never fetched until Gallery tab active!)
  let galleryLoadedOnce = $state(false);
  let gallerySource = $state<GallerySource>("all");
  let galleryCategoryOpen = $state(false);
  let galleryCategoryIndex = $state(0);
  let galleryCatTrigger = $state<HTMLButtonElement | null>(null);
  let galleryCatMenu = $state<HTMLDivElement | null>(null);
  let galleryCatPos = $state({ top: 0, right: 12 });
  let galleryQuery = $state("");
  let wallhavenCategory = $state("all");
  let galleryItems = $state<UnifiedWallpaperItem[]>([]);
  let galleryCounts = $state<UnifiedSourceCounts>({
    all: 0,
    local: 0,
    animeJapan: 0,
    webp: 0,
    gif: 0,
    bing: 0,
    wallhaven: 0,
  });
  let galleryLoading = $state(false);
  let galleryPage = $state(0);
  let galleryHasMore = $state(false);
  let galleryReqGen = 0;
  let thumbKeys = $state<Record<string, string>>({});
  let thumbTooLarge = $state<Record<string, boolean>>({});
  let thumbLoading = $state<Record<string, boolean>>({});

  // Hero text draft synced with persisted preference
  let heroTextDraft = $state(preferences.value("ui.newtab-hero-text"));

  // Weather city search
  let cityQuery = $state("");
  let cityResults = $state<WeatherLocation[]>([]);
  let detectingCity = $state(false);

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  let gallerySearchTimer: ReturnType<typeof setTimeout> | undefined;
  let cityTimer: ReturnType<typeof setTimeout> | undefined;
  let heroTextTimer: ReturnType<typeof setTimeout> | undefined;
  let appliedTimer: ReturnType<typeof setTimeout> | undefined;

  let activeThemeId = $derived(preferences.value("ui.newtab-theme") || "midnight-clouds");
  let activeBgId = $derived(preferences.value("ui.newtab-bg-id"));
  let activeBgKind = $derived(preferences.value("ui.newtab-bg-kind"));
  let dimPct = $derived(Number(preferences.value("ui.newtab-dim-pct")) || 0);
  let blurPx = $derived(Number(preferences.value("ui.newtab-blur-px")) || 0);
  let vignettePct = $derived(Number(preferences.value("ui.newtab-vignette-pct")) || 0);
  let weatherUnit = $derived(
    (preferences.value("ui.newtab-weather-unit") === "f" ? "f" : "c") as TempUnit,
  );
  let weatherSize = $derived(
    (preferences.value("ui.newtab-weather-size") || "regular") as WeatherSize,
  );
  let weatherGlass = $derived(
    (preferences.value("ui.newtab-weather-glass") || "liquid") as WeatherGlass,
  );
  let heroShow = $derived(preferences.value("ui.newtab-wordmark") !== "false");
  let heroMode = $derived(
    preferences.value("ui.newtab-hero-mode") === "custom" ? "custom" : "wordmark",
  );
  let heroFont = $derived((preferences.value("ui.newtab-hero-font") || "zephium") as HeroFont);
  let heroAlign = $derived(preferences.value("ui.newtab-hero-align") || "center");
  let heroOffset = $derived(Number(preferences.value("ui.newtab-hero-offset")) || 0);
  let heroSize = $derived(preferences.value("ui.newtab-hero-size") || "m");
  let clockAlign = $derived(preferences.value("ui.newtab-clock-align") || "follow");
  let favorites = $derived(
    preferences
      .value("ui.newtab-theme-favorites")
      .split(",")
      .filter((s) => s.length > 0),
  );

  let visibleGalleryWarnings = $derived(
    galleryWarnings.filter((w) => !dismissedWarnings[`${w.source}:${w.message}`]),
  );

  onDestroy(() => {
    clearTimeout(searchTimer);
    clearTimeout(gallerySearchTimer);
    clearTimeout(cityTimer);
    clearTimeout(heroTextTimer);
    clearTimeout(appliedTimer);
    applyGen++;
    onpreview(null);
  });

  onMount(() => {
    void loadInstalledThemes();
    void loadCatalog(0, false);

    // Close on Escape (auto-reverts active preview) unless a native file dialog or category menu is active.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (galleryCategoryOpen) {
          e.preventDefault();
          closeGalleryCategoryMenu(true);
          return;
        }
        if (!pickingFile) {
          onpreview(null);
          onclose();
        }
      }
    };
    const onPointerDown = (e: PointerEvent) => {
      if (!galleryCategoryOpen) return;
      const target = e.target as Node | null;
      if (target && !galleryCatTrigger?.contains(target) && !galleryCatMenu?.contains(target)) {
        closeGalleryCategoryMenu(false);
      }
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onPointerDown, true);
    };
  });

  function switchTab(next: MainTab) {
    activeTab = next;
    if (next === "gallery" && !galleryLoadedOnce) {
      galleryLoadedOnce = true;
      void runUnifiedSearch(0, false);
    }
  }

  async function loadInstalledThemes() {
    const list = await commands.startpageListThemes().catch(() => null);
    if (list) installedThemes = list;
  }

  async function loadCatalog(page: number, append: boolean) {
    catalogLoading = true;
    try {
      const res = await commands.startpageCatalogQuery({
        query: catalogQuery,
        source: catalogSource,
        scene: catalogScene,
        favoritesOnly: catalogFavOnly,
        favoriteIds: favorites,
        page,
        pageSize: 24,
      });
      if (res) {
        catalogItems = append ? [...catalogItems, ...res.items] : res.items;
        catalogTotal = res.total;
        catalogPage = res.page;
        catalogHasMore = res.hasMore;
      }
    } finally {
      catalogLoading = false;
    }
  }

  function scheduleCatalogSearch() {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => void loadCatalog(0, false), 160);
  }

  // ── Live Preview-Before-Apply (Zero Side Effects until Apply) ────────

  function previewBuiltInTheme(theme: StartPageThemeView) {
    themeError = "";
    appliedNotice = false;
    applyGen++;
    applyingPreview = false;
    onpreview({ kind: "theme", theme });
  }

  function previewCatalogItem(item: CatalogThemeItem) {
    themeError = "";
    appliedNotice = false;
    applyGen++;
    applyingPreview = false;
    const view: StartPageThemeView = {
      id: item.id,
      name: item.name,
      source: item.source,
      author: null,
      description: null,
      scene: item.scene === "light" ? "day" : "night",
      backgroundKind: "gradient",
      gradientStops: item.gradientStops,
      gradientAngleDeg: 155,
      accentHex: item.accentHex,
      fgHex: item.fgHex,
      addonPackId: null,
      addonAssetFile: null,
      addonAssetIsGif: false,
      scrim: { dimPct: 0, blurPx: 0, vignettePct: 18 },
      weatherAtmosphere: false,
      removable: false,
    };
    onpreview({ kind: "theme", theme: view });
  }

  function sourceDisplayName(source: string): string {
    switch (source) {
      case "anime_japan":
        return m.ntp_gallery_anime_japan();
      case "catppuccin":
        return "Catppuccin";
      case "nordic":
        return "Nordic";
      case "gif":
        return "GIF";
      case "bing":
        return m.ntp_gallery_bing();
      case "wallhaven":
        return m.ntp_gallery_wallhaven();
      case "local":
        return m.ntp_gallery_local();
      default:
        return source;
    }
  }

  function previewGalleryItem(item: UnifiedWallpaperItem) {
    galleryError = "";
    appliedNotice = false;
    applyGen++;
    applyingPreview = false;
    const isGif = item.mediaKind === "gif";
    const localBgId = item.localBgId;
    const thumbKey = thumbKeys[item.id];
    const previewSrc = localBgId
      ? startpageBgUrl(localBgId, false)
      : thumbKey
        ? startpageThumbUrl(thumbKey)
        : null;
    onpreview({
      kind: "media",
      id: item.id,
      title: item.title,
      sourceLabel: sourceDisplayName(item.source),
      previewSrc,
      applyRef: item.applyRef,
      localBgId,
      isGif,
      sizeBytes: item.sizeBytes,
    });
  }

  function cancelPreview() {
    applyGen++;
    applyingPreview = false;
    onpreview(null);
  }

  function flashApplied() {
    appliedNotice = true;
    clearTimeout(appliedTimer);
    appliedTimer = setTimeout(() => {
      appliedNotice = false;
    }, 1800);
  }

  async function confirmApplyPreview() {
    const current = preview;
    if (!current || applyingPreview) return;
    const myGen = ++applyGen;
    applyingPreview = true;
    try {
      if (current.kind === "theme") {
        themeError = "";
        const themeId = current.theme.id;
        await preferences.set("ui.newtab-theme", themeId);
        if (myGen !== applyGen) return;
        await preferences.set(
          "ui.newtab-background",
          themeId === "midnight-clouds" ? "sky" : "theme",
        );
        if (myGen !== applyGen) return;
        await preferences.set("ui.newtab-bg-id", "");
        await preferences.set("ui.newtab-bg-kind", "none");
        const resolved = await commands.startpageResolveTheme(themeId).catch(() => current.theme);
        if (myGen !== applyGen) return;
        if (resolved) onthemechange(resolved);
        onpreview(null);
        flashApplied();
      } else {
        galleryError = "";
        let finalBgId = current.localBgId;
        let finalIsGif = current.isGif;
        if (!finalBgId) {
          const res = await commands.startpageGalleryApply(current.applyRef, current.isGif);
          if (myGen !== applyGen) return;
          if (!res?.ok || !res.bgId) {
            galleryError = res?.error ?? m.ntp_image_failed();
            return;
          }
          finalBgId = res.bgId;
          finalIsGif = res.isGif;
        }
        await preferences.set("ui.newtab-bg-id", finalBgId);
        if (myGen !== applyGen) return;
        await preferences.set("ui.newtab-bg-kind", finalIsGif ? "gif" : "image");
        if (myGen !== applyGen) return;
        await preferences.set("ui.newtab-background", "media");
        if (myGen !== applyGen) return;
        onpreview(null);
        flashApplied();
      }
    } catch {
      if (myGen !== applyGen) return;
      if (current.kind === "theme") themeError = m.ntp_addon_import_failed();
      else galleryError = m.ntp_image_failed();
    } finally {
      if (myGen === applyGen) applyingPreview = false;
    }
  }

  async function toggleFavorite(themeId: string) {
    const next = favorites.includes(themeId)
      ? favorites.filter((id) => id !== themeId)
      : [...favorites, themeId];
    await preferences.set("ui.newtab-theme-favorites", next.slice(0, 32).join(","));
    if (catalogFavOnly) void loadCatalog(0, false);
  }

  async function importThemePack() {
    if (pickingFile) return;
    pickingFile = true;
    themeError = "";
    try {
      const res = await commands.startpageImportAddon();
      if (!res || res.cancelled) return;
      if (!res.ok || !res.theme) {
        themeError = res.error ?? m.ntp_addon_import_failed();
        return;
      }
      await loadInstalledThemes();
      await preferences.set("ui.newtab-addon-id", res.theme.addonPackId ?? "");
      previewBuiltInTheme(res.theme);
    } catch {
      themeError = m.ntp_addon_import_failed();
    } finally {
      pickingFile = false;
    }
  }

  async function removeAddon(packId: string) {
    await commands.startpageRemoveAddon(packId);
    if (preview?.kind === "theme" && preview.theme.id === `addon:${packId}`) {
      onpreview(null);
    }
    if (activeThemeId === `addon:${packId}`) {
      await preferences.set("ui.newtab-theme", "midnight-clouds");
      await preferences.set("ui.newtab-background", "sky");
      const resolved = await commands.startpageResolveTheme("midnight-clouds").catch(() => null);
      if (resolved) onthemechange(resolved);
    }
    await loadInstalledThemes();
  }

  async function pickLocalMedia() {
    if (pickingFile) return;
    pickingFile = true;
    galleryError = "";
    try {
      const res = await commands.startpagePickBackground();
      if (!res || res.cancelled) return;
      if (!res.ok || !res.bgId) {
        galleryError = res.error ?? m.ntp_image_failed();
        return;
      }
      await preferences.set("ui.newtab-bg-id", res.bgId);
      await preferences.set("ui.newtab-bg-kind", res.isGif ? "gif" : "image");
      await preferences.set("ui.newtab-background", "media");
      onpreview(null);
      flashApplied();
      if (activeTab === "gallery") void runUnifiedSearch(0, false);
    } catch {
      galleryError = m.ntp_image_failed();
    } finally {
      pickingFile = false;
    }
  }

  async function clearLocalMedia() {
    await commands.startpageClearBackground();
    await preferences.set("ui.newtab-bg-id", "");
    await preferences.set("ui.newtab-bg-kind", "none");
    await preferences.set("ui.newtab-background", "sky");
    await preferences.set("ui.newtab-theme", "midnight-clouds");
    onpreview(null);
    if (activeTab === "gallery") void runUnifiedSearch(0, false);
  }

  // Bounded concurrency (max 3) thumbnail hydration via kaze-media://localhost/startpage/thumb/<key>
  async function hydrateThumbnails(items: UnifiedWallpaperItem[]) {
    const queue = items.filter(
      (item) => !item.localBgId && item.thumbUrl && !thumbKeys[item.id] && !thumbTooLarge[item.id],
    );
    let index = 0;
    const workers = Array.from({ length: Math.min(3, queue.length) }, async () => {
      while (index < queue.length) {
        const item = queue[index++];
        if (!item) break;
        thumbLoading = { ...thumbLoading, [item.id]: true };
        try {
          const res = await commands.startpageGalleryCacheThumb(item.thumbUrl);
          if (res?.ok && res.thumbKey) {
            thumbKeys = { ...thumbKeys, [item.id]: res.thumbKey };
            // Upgrade live preview immediately if the user is previewing this item.
            if (preview?.kind === "media" && preview.id === item.id) {
              onpreview({ ...preview, previewSrc: startpageThumbUrl(res.thumbKey) });
            }
          } else if (res?.tooLarge) {
            thumbTooLarge = { ...thumbTooLarge, [item.id]: true };
          }
        } catch {
          // Graceful fallback card remains visible.
        } finally {
          thumbLoading = { ...thumbLoading, [item.id]: false };
        }
      }
    });
    await Promise.all(workers);
  }

  async function runUnifiedSearch(page = 0, append = false) {
    const reqId = ++galleryReqGen;
    galleryLoading = true;
    galleryError = "";
    if (!append) {
      dismissedWarnings = {};
    }
    try {
      const res = await commands.startpageGallerySearchAll({
        query: galleryQuery,
        source: gallerySource,
        wallhavenCategory,
        page,
        pageSize: gallerySource === "gif" ? 10 : 16,
      });
      if (reqId !== galleryReqGen || activeTab !== "gallery") return;
      if (res) {
        galleryItems = append ? [...galleryItems, ...res.items] : res.items;
        galleryCounts = res.sourceCounts;
        galleryWarnings = res.sourceWarnings;
        galleryPage = res.page;
        galleryHasMore = res.hasMore;
        void hydrateThumbnails(res.items);
      }
    } catch {
      if (reqId === galleryReqGen && activeTab === "gallery") {
        galleryError = "Couldn't load wallpapers right now. Try again.";
      }
    } finally {
      if (reqId === galleryReqGen) galleryLoading = false;
    }
  }

  function scheduleUnifiedSearch() {
    clearTimeout(gallerySearchTimer);
    gallerySearchTimer = setTimeout(() => void runUnifiedSearch(0, false), 260);
  }

  function selectGallerySource(src: GallerySource) {
    gallerySource = src;
    galleryCategoryOpen = false;
    void runUnifiedSearch(0, false);
  }

  function updateGalleryCatPosition() {
    if (!galleryCatTrigger) return;
    const rect = galleryCatTrigger.getBoundingClientRect();
    const menuHeight = 260;
    const below = rect.bottom + 6;
    const top =
      below + menuHeight > window.innerHeight - 12
        ? Math.max(12, rect.top - menuHeight - 6)
        : below;
    const right = Math.max(12, window.innerWidth - rect.right);
    galleryCatPos = { top, right };
  }

  function openGalleryCategoryMenu() {
    galleryCategoryIndex = Math.max(
      0,
      gallerySources.findIndex((src) => src.id === gallerySource),
    );
    updateGalleryCatPosition();
    galleryCategoryOpen = true;
  }

  function closeGalleryCategoryMenu(restoreFocus: boolean) {
    galleryCategoryOpen = false;
    if (restoreFocus) galleryCatTrigger?.focus();
  }

  function toggleGalleryCategoryMenu() {
    if (galleryCategoryOpen) closeGalleryCategoryMenu(false);
    else openGalleryCategoryMenu();
  }

  function handleGalleryCatKeydown(e: KeyboardEvent) {
    const count = gallerySources.length;
    if (!galleryCategoryOpen) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        openGalleryCategoryMenu();
      }
      return;
    }
    if (e.key === "ArrowDown") {
      e.preventDefault();
      galleryCategoryIndex = (galleryCategoryIndex + 1) % count;
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      galleryCategoryIndex = (galleryCategoryIndex - 1 + count) % count;
    } else if (e.key === "Home") {
      e.preventDefault();
      galleryCategoryIndex = 0;
    } else if (e.key === "End") {
      e.preventDefault();
      galleryCategoryIndex = count - 1;
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      const chosen = gallerySources[galleryCategoryIndex];
      if (chosen) selectGallerySource(chosen.id);
      galleryCatTrigger?.focus();
    } else if (e.key === "Tab") {
      closeGalleryCategoryMenu(false);
    }
  }

  function portalToBody(node: HTMLElement) {
    document.body.appendChild(node);
    return {
      destroy() {
        node.remove();
      },
    };
  }

  function handleHeroTextInput(raw: string) {
    heroTextDraft = raw;
    clearTimeout(heroTextTimer);
    heroTextTimer = setTimeout(() => {
      const clean = sanitizeHeroText(raw);
      void preferences.set("ui.newtab-hero-text", clean);
    }, 180);
  }

  function scheduleCitySearch(value: string) {
    cityQuery = value;
    clearTimeout(cityTimer);
    if (value.trim().length < 2) {
      cityResults = [];
      return;
    }
    cityTimer = setTimeout(async () => {
      const found = await commands.weatherSearchCities(value.trim(), "en").catch(() => null);
      cityResults = found ?? [];
    }, 280);
  }

  async function selectWeatherCity(city: WeatherLocation) {
    cityResults = [];
    cityQuery = "";
    await preferences.set("ui.newtab-weather-auto", "false");
    await preferences.set("ui.newtab-weather-location", serializeLocation(city));
    onweatherlocation(city);
  }

  async function detectWeatherOptIn() {
    detectingCity = true;
    try {
      const loc = await commands.weatherDetectCityOptIn();
      if (loc) {
        await preferences.set("ui.newtab-weather-auto", "true");
        await preferences.set("ui.newtab-weather-location", serializeLocation(loc));
        onweatherlocation(loc);
      }
    } finally {
      detectingCity = false;
    }
  }

  function formatBytes(bytes: number | null): string {
    if (!bytes || bytes <= 0) return "";
    if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  async function resetAll() {
    cancelPreview();
    await commands.startpageClearBackground();
    await preferences.resetNewTab();
    heroTextDraft = "";
    const resolved = await commands.startpageResolveTheme("midnight-clouds").catch(() => null);
    if (resolved) onthemechange(resolved);
  }

  const heroFontOptions: ReadonlyArray<{ id: HeroFont; label: string }> = [
    { id: "zephium", label: "Zephium" },
    { id: "sans", label: "Clean Sans" },
    { id: "serif", label: "Editorial Serif" },
    { id: "mono", label: "Technical Mono" },
    { id: "rounded", label: "Rounded" },
    { id: "pixel", label: "Pixel / Retro" },
  ];

  const gallerySources: ReadonlyArray<{ id: GallerySource; label: () => string }> = [
    { id: "all", label: () => m.ntp_gallery_all() },
    { id: "anime_japan", label: () => m.ntp_gallery_anime_japan() },
    { id: "webp", label: () => m.ntp_gallery_webp() },
    { id: "gif", label: () => m.ntp_gallery_gif() },
    { id: "wallhaven", label: () => m.ntp_gallery_wallhaven() },
    { id: "bing", label: () => m.ntp_gallery_bing() },
    { id: "local", label: () => m.ntp_gallery_local() },
  ];

  function galleryCountFor(src: GallerySource): number {
    switch (src) {
      case "all":
        return galleryCounts.all;
      case "anime_japan":
        return galleryCounts.animeJapan;
      case "webp":
        return galleryCounts.webp;
      case "gif":
        return galleryCounts.gif;
      case "wallhaven":
        return galleryCounts.wallhaven;
      case "bing":
        return galleryCounts.bing;
      case "local":
        return galleryCounts.local;
    }
  }

  let activeGallerySourceLabel = $derived(
    gallerySources.find((src) => src.id === gallerySource)?.label() ?? m.ntp_gallery_all(),
  );
  const galleryCatPresence = createPresence(() => galleryCategoryOpen);
</script>

<aside
  class="drawer"
  data-closing={closing || undefined}
  aria-label={m.settings_customize_newtab()}
  use:airspaceCut={{ key: "newtab-customize", active: true, radius: 22 }}
>
  <header class="drawer-head">
    <h2>{m.settings_customize_newtab()}</h2>
    <div class="head-right">
      {#if onopensettings}
        <button type="button" class="ghost-btn" onclick={onopensettings}>
          {m.ntp_all_settings()}
        </button>
      {/if}
      <button
        type="button"
        class="ghost-btn icon-close"
        onclick={() => {
          onpreview(null);
          onclose();
        }}
        aria-label={m.ntp_close()}
      >
        ×
      </button>
    </div>
  </header>

  <div class="tabs" role="tablist">
    {#each [["themes", m.ntp_tab_themes()], ["gallery", m.ntp_tab_gallery()], ["layout", m.ntp_tab_layout()], ["weather", m.ntp_tab_weather()]] as const as [tabId, tabLabel] (tabId)}
      <button
        type="button"
        role="tab"
        class="tab"
        class:active={activeTab === tabId}
        aria-selected={activeTab === tabId}
        onclick={() => switchTab(tabId)}
      >
        {tabLabel}
      </button>
    {/each}
  </div>

  <div class="drawer-body scrolls" class:has-preview={preview !== null || appliedNotice}>
    {#if activeTab === "themes"}
      {#if themeError}
        <div class="scoped-alert" role="alert">
          <span>{themeError}</span>
          <button
            type="button"
            class="alert-btn"
            onclick={() => (themeError = "")}
            aria-label={m.ntp_dismiss()}
          >
            ×
          </button>
        </div>
      {/if}

      <section class="block">
        <div class="block-head">
          <h3>{m.ntp_builtin_themes()}</h3>
        </div>
        <div class="theme-grid">
          {#each installedThemes as theme (theme.id)}
            {@const isPreviewing = preview?.kind === "theme" && preview.theme.id === theme.id}
            {@const isActive = activeThemeId === theme.id && !activeBgId}
            <div class="theme-card" class:selected={isActive} class:previewing={isPreviewing}>
              <button type="button" class="theme-pick" onclick={() => previewBuiltInTheme(theme)}>
                <span
                  class="swatch"
                  style:background={`linear-gradient(${theme.gradientAngleDeg}deg, ${theme.gradientStops.join(", ")})`}
                >
                  {#if isPreviewing}
                    <span class="card-pill">{m.ntp_previewing()}</span>
                  {:else if isActive}
                    <span class="card-check" aria-hidden="true">✓</span>
                  {/if}
                </span>
                <span class="theme-name">{theme.name}</span>
              </button>
              {#if theme.removable && theme.addonPackId}
                <button
                  type="button"
                  class="remove-btn"
                  aria-label={m.ntp_remove_addon()}
                  onclick={() => void removeAddon(theme.addonPackId!)}
                >
                  ×
                </button>
              {/if}
            </div>
          {/each}

          <!-- Balanced 6th card in 2×3 grid for importing theme packs -->
          <button type="button" class="import-card" onclick={() => void importThemePack()}>
            <span class="import-plus" aria-hidden="true">+</span>
            <span class="import-title">{m.ntp_import_addon()}</span>
            <span class="import-sub">{m.ntp_import_addon_formats()}</span>
          </button>
        </div>
      </section>

      <section class="block">
        <div class="block-head">
          <h3>{m.ntp_mit_catalog({ count: String(catalogTotal) })}</h3>
          <button
            type="button"
            class="fav-toggle"
            class:active={catalogFavOnly}
            aria-pressed={catalogFavOnly}
            onclick={() => {
              catalogFavOnly = !catalogFavOnly;
              void loadCatalog(0, false);
            }}
          >
            ★ {m.ntp_favorites()}
          </button>
        </div>

        <input
          type="search"
          class="field"
          bind:value={catalogQuery}
          placeholder={m.ntp_search_themes()}
          oninput={scheduleCatalogSearch}
        />

        <div class="filter-group">
          <div class="chip-rail">
            {#each [["all", "All"], ["catppuccin", "Catppuccin"], ["tinted", "Tinted"], ["iterm2", "iTerm2"]] as const as [val, label] (val)}
              <button
                type="button"
                class="chip"
                class:active={catalogSource === val}
                onclick={() => {
                  catalogSource = val;
                  void loadCatalog(0, false);
                }}
              >
                {label}
              </button>
            {/each}
          </div>
          <div class="labeled-seg">
            <span class="seg-label">{m.ntp_tone_label()}</span>
            <SegmentedControl
              label={m.ntp_tone_label()}
              size="compact"
              full
              value={catalogScene}
              options={[
                { value: "all", label: "All" },
                { value: "dark", label: "Dark" },
                { value: "light", label: "Light" },
              ]}
              onchange={(val) => {
                catalogScene = val;
                void loadCatalog(0, false);
              }}
            />
          </div>
        </div>

        <div class="theme-grid">
          {#each catalogItems as item (item.id)}
            {@const isPreviewing = preview?.kind === "theme" && preview.theme.id === item.id}
            {@const isActive = activeThemeId === item.id && !activeBgId}
            <div class="theme-card" class:selected={isActive} class:previewing={isPreviewing}>
              <button type="button" class="theme-pick" onclick={() => previewCatalogItem(item)}>
                <span
                  class="swatch"
                  style:background={`linear-gradient(155deg, ${item.gradientStops.join(", ")})`}
                >
                  {#if isPreviewing}
                    <span class="card-pill">{m.ntp_previewing()}</span>
                  {:else if isActive}
                    <span class="card-check" aria-hidden="true">✓</span>
                  {/if}
                </span>
                <span class="theme-name">{item.name}</span>
              </button>
              <button
                type="button"
                class="fav-btn"
                class:active={favorites.includes(item.id)}
                aria-label={m.ntp_favorites()}
                onclick={() => void toggleFavorite(item.id)}
              >
                ★
              </button>
            </div>
          {/each}
        </div>

        {#if catalogHasMore}
          <button
            type="button"
            class="load-more"
            disabled={catalogLoading}
            onclick={() => void loadCatalog(catalogPage + 1, true)}
          >
            {catalogLoading ? "…" : m.ntp_load_more()}
          </button>
        {/if}
      </section>
    {:else if activeTab === "gallery"}
      <div class="gallery-search-row">
        <input
          type="search"
          class="field gallery-search-input"
          bind:value={galleryQuery}
          placeholder={m.ntp_gallery_search_all()}
          oninput={scheduleUnifiedSearch}
        />

        <button
          bind:this={galleryCatTrigger}
          type="button"
          class="gallery-cat-trigger"
          aria-label={m.ntp_source_label()}
          aria-haspopup="listbox"
          aria-expanded={galleryCategoryOpen}
          title={activeGallerySourceLabel}
          onclick={toggleGalleryCategoryMenu}
          onkeydown={handleGalleryCatKeydown}
        >
          <span class="gallery-cat-label">{activeGallerySourceLabel}</span>
          <svg
            class="gallery-cat-chevron"
            aria-hidden="true"
            viewBox="0 0 12 12"
            width="10"
            height="10"
            fill="none"
            stroke="currentColor"
            stroke-width="1.7"
            stroke-linecap="round"
            stroke-linejoin="round"
          >
            <path d="M2.5 4.5L6 8l3.5-3.5" />
          </svg>
        </button>

        {#if galleryCatPresence.rendered}
          <div
            bind:this={galleryCatMenu}
            use:portalToBody
            use:airspaceCut={{
              key: "newtab-gallery-category",
              active: galleryCatPresence.rendered,
              radius: 14,
            }}
            class="gallery-cat-menu"
            data-closing={galleryCatPresence.closing || undefined}
            role="listbox"
            tabindex="-1"
            aria-label={m.ntp_source_label()}
            style:top={`${galleryCatPos.top}px`}
            style:right={`${galleryCatPos.right}px`}
            onkeydown={handleGalleryCatKeydown}
          >
            <div class="gallery-cat-viewport">
              {#each gallerySources as src, index (src.id)}
                {@const count = galleryCountFor(src.id)}
                {@const selected = gallerySource === src.id}
                <button
                  type="button"
                  role="option"
                  class="gallery-cat-item"
                  class:selected
                  class:highlighted={galleryCategoryIndex === index}
                  aria-selected={selected}
                  onmouseenter={() => (galleryCategoryIndex = index)}
                  onclick={() => {
                    selectGallerySource(src.id);
                    galleryCatTrigger?.focus();
                  }}
                >
                  <span class="gallery-cat-item-label">{src.label()}</span>
                  <span class="gallery-cat-item-meta">
                    {#if count > 0}
                      <span class="gallery-cat-count">{count}</span>
                    {/if}
                    {#if selected}
                      <span class="gallery-cat-check" aria-hidden="true">✓</span>
                    {/if}
                  </span>
                </button>
              {/each}
            </div>
          </div>
        {/if}

        <button type="button" class="primary-btn upload-btn" onclick={() => void pickLocalMedia()}>
          {m.ntp_gallery_upload()}
        </button>
      </div>

      {#if gallerySource === "wallhaven"}
        <div class="chip-rail sub-rail">
          {#each [["all", "All"], ["anime_japan", m.ntp_gallery_anime_japan()], ["minimal", "Minimal"], ["dark", "Dark"], ["nature", "Nature"], ["scifi", "Sci-Fi"], ["anime", "Anime"], ["pixel", "Pixel"], ["architecture", "Architecture"]] as const as [cat, label] (cat)}
            <button
              type="button"
              class="chip subtle"
              class:active={wallhavenCategory === cat}
              onclick={() => {
                wallhavenCategory = cat;
                void runUnifiedSearch(0, false);
              }}
            >
              {label}
            </button>
          {/each}
        </div>
      {:else if gallerySource === "bing"}
        <div class="switch-row">
          <Switch
            label={m.ntp_bing_auto_daily()}
            checked={preferences.value("ui.newtab-bing-daily") === "true"}
            onchange={(checked) => void preferences.set("ui.newtab-bing-daily", String(checked))}
          />
        </div>
      {:else if gallerySource === "local"}
        <div class="local-strip">
          <p class="hint">
            {activeBgKind === "gif" ? m.ntp_gif_autopause_hint() : m.ntp_local_media_hint()}
          </p>
          {#if activeBgId}
            <button type="button" class="ghost-btn" onclick={() => void clearLocalMedia()}>
              {m.ntp_clear_background()}
            </button>
          {/if}
        </div>
      {/if}

      {#if galleryError}
        <div class="scoped-alert" role="alert">
          <span>{galleryError}</span>
          <div class="alert-actions">
            <button type="button" class="alert-btn" onclick={() => void runUnifiedSearch(0, false)}>
              {m.ntp_retry()}
            </button>
            <button
              type="button"
              class="alert-btn"
              onclick={() => (galleryError = "")}
              aria-label={m.ntp_dismiss()}
            >
              ×
            </button>
          </div>
        </div>
      {/if}

      {#each visibleGalleryWarnings as warning (`${warning.source}:${warning.message}`)}
        <div class="scoped-alert" role="alert">
          <span>{warning.message}</span>
          <div class="alert-actions">
            <button type="button" class="alert-btn" onclick={() => void runUnifiedSearch(0, false)}>
              {m.ntp_retry()}
            </button>
            <button
              type="button"
              class="alert-btn"
              onclick={() => {
                dismissedWarnings = {
                  ...dismissedWarnings,
                  [`${warning.source}:${warning.message}`]: true,
                };
              }}
              aria-label={m.ntp_dismiss()}
            >
              ×
            </button>
          </div>
        </div>
      {/each}

      {#if galleryLoading && galleryItems.length === 0}
        <p class="hint">{m.surface_loading()}</p>
      {:else if galleryItems.length === 0}
        <p class="hint">
          {gallerySource === "local" && galleryCounts.local === 0
            ? m.ntp_local_media_hint()
            : m.ntp_gallery_empty()}
        </p>
      {:else}
        <div class="media-grid">
          {#each galleryItems as item (item.id)}
            {@const isGif = item.mediaKind === "gif"}
            {@const tKey = thumbKeys[item.id]}
            {@const imgSrc = item.localBgId
              ? startpageBgUrl(item.localBgId, true)
              : tKey
                ? startpageThumbUrl(tKey)
                : null}
            {@const isPreviewing = preview?.kind === "media" && preview.id === item.id}
            {@const isActive =
              activeBgId.length > 0 && item.localBgId !== null && item.localBgId === activeBgId}
            <button
              type="button"
              class="media-card"
              class:selected={isActive}
              class:previewing={isPreviewing}
              onclick={() => previewGalleryItem(item)}
            >
              <div class="media-preview">
                {#if imgSrc}
                  <img src={imgSrc} alt={item.title} loading="lazy" decoding="async" />
                {:else if thumbTooLarge[item.id]}
                  <div class="media-fallback">
                    <span>GIF · {formatBytes(item.sizeBytes)}</span>
                  </div>
                {:else}
                  <div class="media-fallback">
                    <span>{thumbLoading[item.id] ? "…" : isGif ? "GIF" : "HD"}</span>
                  </div>
                {/if}
                <span class="badge-tl">
                  {#if isGif}
                    GIF {formatBytes(item.sizeBytes)}
                  {:else}
                    {sourceDisplayName(item.source)}
                  {/if}
                </span>
                {#if isPreviewing}
                  <span class="card-pill">{m.ntp_previewing()}</span>
                {:else if isActive}
                  <span class="card-check" aria-hidden="true">✓</span>
                {/if}
              </div>
              <div class="media-meta">
                <span class="media-title" title={item.copyright ?? item.title}>{item.title}</span>
                <span class="media-source">
                  {item.attribution}{#if item.resolution}
                    · {item.resolution}{/if}
                </span>
              </div>
            </button>
          {/each}
        </div>
        {#if galleryHasMore}
          <button
            type="button"
            class="load-more"
            disabled={galleryLoading}
            onclick={() => void runUnifiedSearch(galleryPage + 1, true)}
          >
            {galleryLoading ? "…" : m.ntp_load_more()}
          </button>
        {/if}
      {/if}
    {:else if activeTab === "layout"}
      <section class="block">
        <h3>{m.ntp_hero_title()}</h3>
        <Switch
          label={m.ntp_hero_show()}
          checked={heroShow}
          onchange={(checked) => void preferences.set("ui.newtab-wordmark", String(checked))}
        />

        {#if heroShow}
          <SegmentedControl
            label={m.ntp_hero_title()}
            size="compact"
            full
            value={heroMode}
            options={[
              { value: "wordmark", label: m.ntp_hero_mode_wordmark() },
              { value: "custom", label: m.ntp_hero_mode_custom() },
            ]}
            onchange={(val) => void preferences.set("ui.newtab-hero-mode", val)}
          />

          {#if heroMode === "custom"}
            <input
              type="text"
              class="field"
              maxlength="48"
              value={heroTextDraft}
              placeholder={m.ntp_hero_text_placeholder()}
              oninput={(e) => handleHeroTextInput((e.currentTarget as HTMLInputElement).value)}
            />

            <div class="sub-block">
              <span class="seg-label">{m.ntp_hero_font()}</span>
              <div class="font-grid">
                {#each heroFontOptions as opt (opt.id)}
                  <button
                    type="button"
                    class="font-chip"
                    class:active={heroFont === opt.id}
                    style:font-family={`var(--font-hero-${opt.id})`}
                    onclick={() => void preferences.set("ui.newtab-hero-font", opt.id)}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
            </div>
          {/if}

          <div class="labeled-seg">
            <span class="seg-label">{m.ntp_hero_size()}</span>
            <SegmentedControl
              label={m.ntp_hero_size()}
              size="compact"
              full
              value={heroSize}
              options={[
                { value: "s", label: "S" },
                { value: "m", label: "M" },
                { value: "l", label: "L" },
              ]}
              onchange={(val) => void preferences.set("ui.newtab-hero-size", val)}
            />
          </div>

          <div class="labeled-seg">
            <span class="seg-label">{m.ntp_hero_align()}</span>
            <SegmentedControl
              label={m.ntp_hero_align()}
              size="compact"
              full
              value={heroAlign}
              options={[
                { value: "left", label: "Left" },
                { value: "center", label: "Center" },
                { value: "right", label: "Right" },
              ]}
              onchange={(val) => void preferences.set("ui.newtab-hero-align", val)}
            />
          </div>

          <div class="slider-block">
            <div class="slider-head">
              <span>{m.ntp_hero_offset()} ({heroOffset > 0 ? `+${heroOffset}` : heroOffset}%)</span>
              {#if heroOffset !== 0}
                <button
                  type="button"
                  class="mini-reset"
                  onclick={() => void preferences.set("ui.newtab-hero-offset", "0")}
                >
                  {m.ntp_hero_offset_reset()}
                </button>
              {/if}
            </div>
            <input
              type="range"
              min="-35"
              max="35"
              value={heroOffset}
              oninput={(e) =>
                void preferences.set(
                  "ui.newtab-hero-offset",
                  (e.currentTarget as HTMLInputElement).value,
                )}
            />
          </div>
        {/if}
      </section>

      <section class="block">
        <h3>{m.settings_newtab_content()}</h3>
        <Switch
          label={m.ntp_clock_label()}
          checked={preferences.value("ui.newtab-clock") !== "false"}
          onchange={(checked) => void preferences.set("ui.newtab-clock", String(checked))}
        />
        <div class="labeled-seg">
          <span class="seg-label">{m.ntp_clock_align()}</span>
          <SegmentedControl
            label={m.ntp_clock_align()}
            size="compact"
            full
            value={clockAlign}
            options={[
              { value: "follow", label: m.ntp_clock_align_follow() },
              { value: "center", label: m.ntp_clock_align_center() },
            ]}
            onchange={(val) => void preferences.set("ui.newtab-clock-align", val)}
          />
        </div>
        <Switch
          label={m.ntp_trackers_blocked()}
          checked={preferences.value("ui.newtab-trackers") !== "false"}
          onchange={(checked) => void preferences.set("ui.newtab-trackers", String(checked))}
        />
      </section>

      <section class="block">
        <h3>{m.ntp_scrim_title()}</h3>
        <label class="slider-row">
          <span>{m.ntp_scrim_dim()} ({dimPct}%)</span>
          <input
            type="range"
            min="0"
            max="85"
            value={dimPct}
            oninput={(e) =>
              void preferences.set(
                "ui.newtab-dim-pct",
                (e.currentTarget as HTMLInputElement).value,
              )}
          />
        </label>
        <label class="slider-row">
          <span>{m.ntp_scrim_blur()} ({blurPx}px)</span>
          <input
            type="range"
            min="0"
            max="24"
            value={blurPx}
            oninput={(e) =>
              void preferences.set(
                "ui.newtab-blur-px",
                (e.currentTarget as HTMLInputElement).value,
              )}
          />
        </label>
        <label class="slider-row">
          <span>{m.ntp_scrim_vignette()} ({vignettePct}%)</span>
          <input
            type="range"
            min="0"
            max="80"
            value={vignettePct}
            oninput={(e) =>
              void preferences.set(
                "ui.newtab-vignette-pct",
                (e.currentTarget as HTMLInputElement).value,
              )}
          />
        </label>
        <button type="button" class="ghost-btn" onclick={() => void resetAll()}>
          {m.ntp_reset()}
        </button>
      </section>
    {:else}
      <section class="block">
        <h3>{m.ntp_weather_title()}</h3>
        <Switch
          label={m.ntp_weather_show()}
          checked={preferences.value("ui.newtab-weather-enabled") !== "false"}
          onchange={(checked) => void preferences.set("ui.newtab-weather-enabled", String(checked))}
        />
        <Switch
          label={m.ntp_weather_atmosphere()}
          checked={preferences.value("ui.newtab-weather-atmosphere") === "true"}
          onchange={(checked) =>
            void preferences.set("ui.newtab-weather-atmosphere", String(checked))}
        />

        <div class="labeled-seg">
          <span class="seg-label">{m.ntp_weather_size()}</span>
          <SegmentedControl
            label={m.ntp_weather_size()}
            size="compact"
            full
            value={weatherSize}
            options={[
              { value: "compact", label: m.ntp_weather_size_compact() },
              { value: "regular", label: m.ntp_weather_size_regular() },
              { value: "large", label: m.ntp_weather_size_large() },
            ]}
            onchange={(val) => void preferences.set("ui.newtab-weather-size", val)}
          />
        </div>

        <div class="labeled-seg">
          <span class="seg-label">{m.ntp_weather_surface()}</span>
          <SegmentedControl
            label={m.ntp_weather_surface()}
            size="compact"
            full
            value={weatherGlass}
            options={[
              { value: "minimal", label: m.ntp_weather_surface_minimal() },
              { value: "frosted", label: m.ntp_weather_surface_frosted() },
              { value: "liquid", label: m.ntp_weather_surface_liquid() },
            ]}
            onchange={(val) => void preferences.set("ui.newtab-weather-glass", val)}
          />
        </div>

        <div class="action-row">
          <SegmentedControl
            label={m.ntp_weather_unit()}
            size="compact"
            value={weatherUnit}
            options={[
              { value: "c", label: "°C" },
              { value: "f", label: "°F" },
            ]}
            onchange={(val) => void preferences.set("ui.newtab-weather-unit", val)}
          />
          <button
            type="button"
            class="ghost-btn"
            disabled={detectingCity}
            onclick={() => void detectWeatherOptIn()}
          >
            {detectingCity ? "…" : m.ntp_weather_detect_area()}
          </button>
        </div>

        <input
          type="search"
          class="field"
          value={cityQuery}
          placeholder={m.ntp_weather_search_placeholder()}
          oninput={(e) => scheduleCitySearch((e.currentTarget as HTMLInputElement).value)}
        />
        {#if cityResults.length > 0}
          <ul class="city-list">
            {#each cityResults as city (`${city.name}-${city.latitude}-${city.longitude}`)}
              <li>
                <button type="button" class="city-row" onclick={() => void selectWeatherCity(city)}>
                  <span>{city.name}</span>
                  <span class="hint">{[city.admin1, city.country].filter(Boolean).join(", ")}</span>
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {/if}
  </div>

  <!-- Sticky Preview Bar docked at the bottom of the drawer -->
  {#if preview}
    <footer class="preview-bar" role="status" aria-live="polite">
      <div class="preview-info">
        <span class="preview-kicker">
          {m.ntp_previewing()} · {preview.kind === "theme"
            ? preview.theme.source
            : preview.sourceLabel}
          {#if preview.kind === "media" && preview.sizeBytes}
            · {formatBytes(preview.sizeBytes)}
          {/if}
        </span>
        <span class="preview-title">
          {preview.kind === "theme" ? preview.theme.name : preview.title}
        </span>
      </div>
      <div class="preview-actions">
        <button type="button" class="ghost-btn" onclick={cancelPreview}>
          {m.ntp_preview_cancel()}
        </button>
        <button
          type="button"
          class="primary-btn"
          disabled={applyingPreview}
          onclick={() => void confirmApplyPreview()}
        >
          {applyingPreview ? m.ntp_applying() : m.ntp_apply()}
        </button>
      </div>
    </footer>
  {:else if appliedNotice}
    <footer class="preview-bar applied-bar" role="status" aria-live="polite">
      <span class="applied-text">✓ {m.ntp_preview_applied()}</span>
    </footer>
  {/if}
</aside>

<style>
  .drawer {
    position: absolute;
    z-index: 25;
    inset-block: 12px;
    inset-inline-end: 12px;
    inline-size: min(380px, calc(100% - 24px));
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-panel);
    background: var(--color-surface);
    box-shadow: var(--shadow-overlay);
    color: var(--color-text);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    animation: drawer-slide-in var(--motion-slow) var(--ease-emphasized);
  }

  .drawer[data-closing="true"] {
    pointer-events: none;
    animation: drawer-slide-out var(--motion-fast) var(--ease-exit) forwards;
  }

  .drawer[data-closing="true"] > :global(*) {
    opacity: 0;
    transition: opacity var(--motion-fast) var(--ease-exit);
  }

  @keyframes drawer-slide-in {
    from {
      translate: 20px 0;
    }
  }

  @keyframes drawer-slide-out {
    to {
      translate: 18px 0;
    }
  }

  .drawer-head {
    padding: 12px 14px 10px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    border-bottom: 1px solid var(--color-border);
  }

  .drawer-head h2 {
    margin: 0;
    font-size: var(--text-page-title);
    font-weight: 600;
  }

  .head-right {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .icon-close {
    inline-size: 26px;
    padding-inline: 0;
  }

  .tabs {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 4px;
    padding: 8px 10px;
    border-bottom: 1px solid var(--color-border);
  }

  .tab {
    block-size: var(--control-regular);
    border: 0;
    border-radius: var(--radius-control-compact);
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: var(--text-label);
    font-weight: 500;
    cursor: default;
    transition:
      background-color var(--motion-instant) var(--ease-smooth),
      color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  .tab:hover {
    color: var(--color-text);
  }

  .tab:active {
    scale: 0.96;
    transition-duration: var(--motion-instant);
  }

  .tab.active {
    background: var(--color-fill-active);
    color: var(--color-text);
  }

  .drawer-body {
    flex: 1;
    overflow-y: auto;
    padding: 12px 14px 18px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .drawer-body.has-preview {
    padding-block-end: 24px;
  }

  .block {
    display: flex;
    flex-direction: column;
    gap: 10px;
    animation: drawer-section-in var(--motion-base) var(--ease-emphasized);
  }

  @keyframes drawer-section-in {
    from {
      opacity: 0;
      translate: 0 6px;
    }
  }

  .sub-block {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .block-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .block h3 {
    margin: 0;
    font-size: var(--text-label);
    font-weight: 600;
    color: var(--color-label-secondary);
  }

  .theme-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .theme-card {
    position: relative;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-row);
    background: var(--color-fill);
    overflow: hidden;
    transition:
      border-color var(--motion-instant) var(--ease-smooth),
      translate var(--motion-fast) var(--ease-out),
      scale var(--motion-base) var(--ease-spring);
  }

  .theme-card:hover {
    translate: 0 -1px;
  }

  .theme-card:active {
    scale: 0.98;
    transition-duration: var(--motion-instant);
  }

  .theme-card.selected,
  .theme-card.previewing {
    border-color: var(--color-lit);
  }

  .theme-pick {
    inline-size: 100%;
    padding: 6px;
    border: 0;
    background: transparent;
    color: var(--color-text);
    font: inherit;
    text-align: start;
    display: flex;
    flex-direction: column;
    gap: 6px;
    cursor: default;
  }

  .swatch {
    position: relative;
    display: block;
    inline-size: 100%;
    block-size: 40px;
    border-radius: var(--radius-inset);
  }

  .import-card {
    border: 1px dashed var(--color-border-strong);
    border-radius: var(--radius-row);
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    padding: 8px;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 2px;
    cursor: default;
    transition:
      background-color var(--motion-instant) var(--ease-smooth),
      color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  .import-card:hover {
    background: var(--color-fill-hover);
    color: var(--color-text);
  }

  .import-card:active {
    scale: 0.98;
    transition-duration: var(--motion-instant);
  }

  .import-plus {
    font-size: var(--text-page-title);
    line-height: 1;
  }

  .import-title {
    font-size: var(--text-caption);
    font-weight: 600;
  }

  .import-sub {
    font-size: var(--text-caption);
    color: var(--color-faint);
  }

  .card-pill,
  .card-check {
    position: absolute;
    inset-block-start: 4px;
    inset-inline-end: 4px;
    padding: 1px 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-lit);
    color: var(--color-on-lit);
    font-size: var(--text-caption);
    font-weight: 600;
    line-height: 16px;
  }

  .card-check {
    inline-size: 18px;
    block-size: 18px;
    padding: 0;
    display: grid;
    place-items: center;
  }

  .theme-name {
    font-size: var(--text-caption);
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding-inline-end: 20px;
  }

  .fav-btn,
  .remove-btn {
    position: absolute;
    inset-block-end: 4px;
    inset-inline-end: 4px;
    inline-size: 22px;
    block-size: 22px;
    border: 0;
    border-radius: var(--radius-capsule);
    background: transparent;
    color: var(--color-faint);
    font: inherit;
    font-size: var(--text-caption);
    cursor: default;
  }

  .fav-btn.active {
    color: var(--color-warning);
  }

  .filter-group {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .labeled-seg {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .seg-label {
    font-size: var(--text-caption);
    font-weight: 500;
    color: var(--color-muted);
  }

  .chip-rail {
    flex: none;
    display: flex;
    flex-wrap: nowrap;
    gap: 6px;
    overflow-x: auto;
    padding-block-end: 2px;
  }

  .chip-rail.sub-rail {
    margin-block-start: -6px;
  }

  .action-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }

  .gallery-search-row {
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
    min-inline-size: 0;
  }

  .gallery-search-input {
    flex: 1 1 0;
    min-inline-size: 0;
  }

  .gallery-cat-trigger {
    flex: none;
    max-inline-size: 108px;
    min-inline-size: 0;
    block-size: var(--control-regular);
    padding-inline: 8px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-control-compact);
    background: var(--color-control);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-caption);
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    cursor: default;
    transition:
      background-color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  .gallery-cat-trigger:hover {
    background: var(--color-control-hover);
  }

  .gallery-cat-trigger:active {
    scale: 0.96;
    transition-duration: var(--motion-instant);
  }

  .gallery-cat-label {
    min-inline-size: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .gallery-cat-chevron {
    flex: none;
    color: var(--color-muted);
    transition: rotate var(--motion-base) var(--ease-out);
  }

  .gallery-cat-trigger[aria-expanded="true"] .gallery-cat-chevron {
    rotate: 180deg;
  }

  .gallery-cat-menu {
    position: fixed;
    z-index: 90;
    min-inline-size: 184px;
    max-inline-size: calc(100vw - 24px);
    padding: 4px;
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-control);
    background: var(--color-float);
    box-shadow: var(--shadow-float);
    color: var(--color-text);
    overflow: hidden;
    transform-origin: top right;
    animation: gallery-cat-in var(--motion-base) var(--ease-emphasized);
  }

  .gallery-cat-menu[data-closing="true"] {
    pointer-events: none;
    animation: gallery-cat-out var(--motion-fast) var(--ease-exit) forwards;
  }

  .gallery-cat-viewport {
    display: flex;
    flex-direction: column;
    gap: 2px;
    animation: drawer-section-in var(--motion-fast) var(--ease-emphasized);
  }

  .gallery-cat-menu[data-closing="true"] .gallery-cat-viewport {
    opacity: 0;
    transition: opacity var(--motion-fast) var(--ease-exit);
  }

  @keyframes gallery-cat-in {
    from {
      scale: 0.96;
      translate: 0 -6px;
    }
  }

  @keyframes gallery-cat-out {
    to {
      scale: 0.96;
      translate: 0 -4px;
    }
  }

  .gallery-cat-item {
    inline-size: 100%;
    block-size: var(--control-regular);
    padding-inline: 8px;
    border: 0;
    border-radius: var(--radius-inset);
    background: transparent;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    font: inherit;
    font-size: var(--text-label);
    color: var(--color-text);
    text-align: start;
    cursor: default;
    outline: none;
    transition: background-color var(--motion-instant) var(--ease-smooth);
  }

  .gallery-cat-item.highlighted {
    background: var(--color-fill-hover);
  }

  .gallery-cat-item.selected {
    background: var(--color-fill-active);
    font-weight: 600;
  }

  .gallery-cat-item-label {
    min-inline-size: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .gallery-cat-item-meta {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .gallery-cat-count {
    font-size: var(--text-caption);
    color: var(--color-muted);
    font-variant-numeric: tabular-nums;
  }

  .gallery-cat-check {
    font-size: var(--text-caption);
    color: var(--color-lit);
  }

  .gallery-search-row .upload-btn {
    flex: none;
    block-size: var(--control-regular);
  }

  .chip,
  .fav-toggle,
  .ghost-btn,
  .primary-btn,
  .load-more,
  .alert-btn,
  .mini-reset {
    flex: none;
    block-size: var(--control-height);
    padding-inline: 10px;
    border: 0;
    border-radius: var(--radius-control-compact);
    background: var(--color-control);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-caption);
    font-weight: 500;
    white-space: nowrap;
    cursor: default;
    transition:
      background-color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  :is(.chip, .fav-toggle, .ghost-btn, .primary-btn, .load-more, .alert-btn, .mini-reset):active:not(
      :disabled
    ) {
    scale: 0.96;
    transition-duration: var(--motion-instant);
  }

  .chip.subtle {
    background: var(--color-fill);
    color: var(--color-muted);
  }

  .chip.active,
  .fav-toggle.active,
  .primary-btn {
    background: var(--color-lit);
    color: var(--color-on-lit);
  }

  .ghost-btn:hover,
  .chip:hover:not(.active),
  .fav-toggle:hover:not(.active),
  .load-more:hover,
  .alert-btn:hover,
  .mini-reset:hover {
    background: var(--color-control-hover);
  }

  .primary-btn:disabled {
    opacity: 0.6;
  }

  .primary-btn:hover:not(:disabled) {
    background: var(--color-lit-hover);
  }

  .field {
    inline-size: 100%;
    min-inline-size: 0;
    block-size: var(--control-regular);
    padding-inline: 10px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-control-compact);
    background: var(--color-field);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-label);
  }

  .media-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .media-card {
    padding: 0;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-row);
    background: var(--color-fill);
    color: var(--color-text);
    font: inherit;
    text-align: start;
    overflow: hidden;
    display: flex;
    flex-direction: column;
    cursor: default;
    transition:
      border-color var(--motion-instant) var(--ease-smooth),
      translate var(--motion-fast) var(--ease-out),
      scale var(--motion-base) var(--ease-spring);
  }

  .media-card:hover {
    border-color: var(--color-border-strong);
    translate: 0 -1px;
  }

  .media-card:active {
    scale: 0.98;
    transition-duration: var(--motion-instant);
  }

  .media-card.selected,
  .media-card.previewing {
    border-color: var(--color-lit);
  }

  .media-preview {
    position: relative;
    inline-size: 100%;
    aspect-ratio: 16 / 10;
    background: var(--color-raised);
    overflow: hidden;
  }

  .media-preview img {
    inline-size: 100%;
    block-size: 100%;
    object-fit: cover;
    display: block;
    transition: scale var(--motion-slow) var(--ease-out);
  }

  .media-card:hover .media-preview img {
    scale: 1.03;
  }

  .media-fallback {
    inline-size: 100%;
    block-size: 100%;
    display: grid;
    place-items: center;
    color: var(--color-faint);
    font-size: var(--text-caption);
  }

  .badge-tl {
    position: absolute;
    inset-block-start: 4px;
    inset-inline-start: 4px;
    padding: 1px 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-surface);
    color: var(--color-text);
    font-size: var(--text-caption);
    line-height: 16px;
  }

  .media-meta {
    padding: 6px 8px 8px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-inline-size: 0;
  }

  .media-title {
    font-size: var(--text-caption);
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .media-source {
    font-size: var(--text-caption);
    color: var(--color-faint);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .font-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 6px;
  }

  .font-chip {
    block-size: var(--control-regular);
    padding-inline: 8px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-control-compact);
    background: var(--color-fill);
    color: var(--color-text);
    font-size: var(--text-label);
    cursor: default;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .font-chip.active {
    border-color: var(--color-lit);
    background: var(--color-fill-active);
  }

  .slider-block {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .slider-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: var(--text-label);
    color: var(--color-label-secondary);
  }

  .slider-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    font-size: var(--text-label);
    color: var(--color-label-secondary);
  }

  .slider-row input[type="range"] {
    inline-size: 140px;
  }

  .local-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .switch-row {
    display: flex;
    align-items: center;
  }

  .city-list {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .city-row {
    inline-size: 100%;
    padding: 6px 8px;
    border: 0;
    border-radius: var(--radius-row);
    background: var(--color-fill);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-label);
    display: flex;
    justify-content: space-between;
    gap: 8px;
    cursor: default;
  }

  .hint {
    margin: 0;
    color: var(--color-faint);
    font-size: var(--text-caption);
  }

  .scoped-alert {
    padding: 8px 10px;
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-row);
    background: var(--color-raised);
    color: var(--color-danger);
    font-size: var(--text-caption);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .alert-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: none;
  }

  .preview-bar {
    flex: none;
    padding: 10px 12px;
    border-top: 1px solid var(--color-border-strong);
    background: var(--color-raised);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .preview-info {
    min-inline-size: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .preview-kicker {
    font-size: var(--text-caption);
    color: var(--color-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .preview-title {
    font-size: var(--text-label);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .preview-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }

  .applied-bar {
    justify-content: center;
  }

  .applied-text {
    font-size: var(--text-label);
    font-weight: 600;
    color: var(--color-success);
  }

  /* Tier 2 Drawer & Tier 3 Nested Cards (ZERO nested backdrop-filter) in Liquid Glass */
  :global(:root[data-surface="liquid-glass"]) .drawer {
    background: var(--glass-tint-drawer);
    backdrop-filter: var(--glass-backdrop);
    box-shadow: var(--shadow-overlay), var(--glass-rim-shadow);
  }

  :global(:root[data-surface="liquid-glass"]) .tab.active,
  :global(:root[data-surface="liquid-glass"]) .gallery-cat-trigger {
    background: var(--glass-sublens-bg);
    box-shadow: var(--glass-sublens-shadow);
  }

  :global(:root[data-surface="liquid-glass"]) .gallery-cat-menu {
    border-color: transparent;
    background: var(--glass-tint-panel);
    backdrop-filter: var(--glass-backdrop);
    box-shadow: var(--shadow-float), var(--glass-rim-shadow);
  }

  :global(:root[data-surface="liquid-glass"]) :is(.theme-card, .media-card, .import-card) {
    background: var(--glass-card-bg);
    box-shadow: var(--glass-rim-shadow);
  }
</style>
