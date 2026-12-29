<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import {
    commands,
    type CatalogThemeItem,
    type GalleryMediaItem,
    type StartPageThemeView,
    type WeatherLocation,
  } from "$shared/ipc/bindings";
  import { preferences } from "$domain/preferences";
  import { airspaceCut } from "$session/airspace.svelte";
  import * as m from "$shared/i18n/messages";
  import { serializeLocation, startpageThumbUrl, type TempUnit } from "../lib/weather";

  let {
    onclose,
    onthemechange,
    onweatherlocation,
    onopensettings,
  }: {
    onclose: () => void;
    onthemechange: (theme: StartPageThemeView) => void;
    onweatherlocation: (loc: WeatherLocation) => void;
    onopensettings?: () => void;
  } = $props();

  type MainTab = "themes" | "gallery" | "weather";
  type GallerySub = "local" | "bing" | "wallhaven" | "webp" | "gif";

  let activeTab = $state<MainTab>("themes");
  let gallerySub = $state<GallerySub>("local");
  let pickingFile = $state(false);
  let statusError = $state("");
  let applyingId = $state<string | null>(null);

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

  // Gallery state
  let galleryItems = $state<GalleryMediaItem[]>([]);
  let galleryLoading = $state(false);
  let galleryPage = $state(0);
  let galleryHasMore = $state(false);
  let wallhavenQuery = $state("");
  let wallhavenCategory = $state("all");
  let curatedCollection = $state("all");
  let thumbKeys = $state<Record<string, string>>({});
  let thumbTooLarge = $state<Record<string, boolean>>({});
  let thumbLoading = $state<Record<string, boolean>>({});

  // Weather city search in Weather & Layout tab
  let cityQuery = $state("");
  let cityResults = $state<WeatherLocation[]>([]);
  let detectingCity = $state(false);

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  let wallhavenTimer: ReturnType<typeof setTimeout> | undefined;
  let cityTimer: ReturnType<typeof setTimeout> | undefined;

  let activeThemeId = $derived(preferences.value("ui.newtab-theme") || "midnight-clouds");
  let activeBgId = $derived(preferences.value("ui.newtab-bg-id"));
  let activeBgKind = $derived(preferences.value("ui.newtab-bg-kind"));
  let dimPct = $derived(Number(preferences.value("ui.newtab-dim-pct")) || 0);
  let blurPx = $derived(Number(preferences.value("ui.newtab-blur-px")) || 0);
  let vignettePct = $derived(Number(preferences.value("ui.newtab-vignette-pct")) || 0);
  let weatherUnit = $derived(
    (preferences.value("ui.newtab-weather-unit") === "f" ? "f" : "c") as TempUnit,
  );
  let favorites = $derived(
    preferences
      .value("ui.newtab-theme-favorites")
      .split(",")
      .filter((s) => s.length > 0),
  );

  onDestroy(() => {
    clearTimeout(searchTimer);
    clearTimeout(wallhavenTimer);
    clearTimeout(cityTimer);
  });

  onMount(() => {
    void loadInstalledThemes();
    void loadCatalog(0, false);

    // Close on Escape unless a native file dialog is active.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !pickingFile) onclose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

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

  async function selectTheme(themeId: string) {
    statusError = "";
    await preferences.set("ui.newtab-theme", themeId);
    await preferences.set("ui.newtab-background", themeId === "midnight-clouds" ? "sky" : "theme");
    await preferences.set("ui.newtab-bg-id", "");
    await preferences.set("ui.newtab-bg-kind", "none");
    const resolved = await commands.startpageResolveTheme(themeId).catch(() => null);
    if (resolved) onthemechange(resolved);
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
    statusError = "";
    try {
      const res = await commands.startpageImportAddon();
      if (!res || res.cancelled) return;
      if (!res.ok || !res.theme) {
        statusError = res.error ?? m.ntp_addon_import_failed();
        return;
      }
      await loadInstalledThemes();
      await preferences.set("ui.newtab-addon-id", res.theme.addonPackId ?? "");
      await selectTheme(res.theme.id);
    } catch {
      statusError = m.ntp_addon_import_failed();
    } finally {
      pickingFile = false;
    }
  }

  async function removeAddon(packId: string) {
    await commands.startpageRemoveAddon(packId);
    if (activeThemeId === `addon:${packId}`) {
      await selectTheme("midnight-clouds");
    }
    await loadInstalledThemes();
  }

  async function pickLocalMedia() {
    if (pickingFile) return;
    pickingFile = true;
    statusError = "";
    try {
      const res = await commands.startpagePickBackground();
      if (!res || res.cancelled) return;
      if (!res.ok || !res.bgId) {
        statusError = res.error ?? m.ntp_image_failed();
        return;
      }
      await preferences.set("ui.newtab-bg-id", res.bgId);
      await preferences.set("ui.newtab-bg-kind", res.isGif ? "gif" : "image");
      await preferences.set("ui.newtab-background", "media");
    } catch {
      statusError = m.ntp_image_failed();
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
  }

  // Bounded concurrency (max 3) thumbnail hydration via zephium-media://localhost/startpage/thumb/<key>
  async function hydrateThumbnails(items: GalleryMediaItem[]) {
    const queue = items.filter((item) => !thumbKeys[item.id] && !thumbTooLarge[item.id]);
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

  async function loadGallerySub(sub: GallerySub, page = 0, append = false) {
    gallerySub = sub;
    statusError = "";
    if (sub === "local") {
      galleryItems = [];
      return;
    }
    galleryLoading = true;
    try {
      let res = null;
      if (sub === "bing") {
        res = await commands.startpageGalleryBing(false);
      } else if (sub === "wallhaven") {
        res = await commands.startpageGalleryWallhaven({
          query: wallhavenQuery,
          category: wallhavenCategory,
          sorting: "toplist",
          page: page + 1,
        });
      } else {
        res = await commands.startpageGalleryCurated({
          kind: sub === "gif" ? "gif" : "webp",
          collection: curatedCollection,
          query: "",
          page,
          pageSize: sub === "gif" ? 8 : 12,
        });
      }
      if (res) {
        if (res.error) statusError = res.error;
        galleryItems = append ? [...galleryItems, ...res.items] : res.items;
        galleryPage = page;
        galleryHasMore = res.hasMore;
        void hydrateThumbnails(res.items);
      }
    } finally {
      galleryLoading = false;
    }
  }

  async function applyGalleryItem(item: GalleryMediaItem) {
    if (applyingId) return;
    applyingId = item.id;
    statusError = "";
    try {
      const res = await commands.startpageGalleryApply(item.fullUrl, item.isGif);
      if (!res?.ok || !res.bgId) {
        statusError = res?.error ?? m.ntp_image_failed();
        return;
      }
      await preferences.set("ui.newtab-bg-id", res.bgId);
      await preferences.set("ui.newtab-bg-kind", res.isGif ? "gif" : "image");
      await preferences.set("ui.newtab-background", "media");
    } catch {
      statusError = m.ntp_image_failed();
    } finally {
      applyingId = null;
    }
  }

  function scheduleWallhaven() {
    clearTimeout(wallhavenTimer);
    wallhavenTimer = setTimeout(() => void loadGallerySub("wallhaven", 0, false), 320);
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
    await commands.startpageClearBackground();
    await preferences.resetNewTab();
    await selectTheme("midnight-clouds");
  }
</script>

<aside
  class="drawer"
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
      <button type="button" class="ghost-btn" onclick={onclose} aria-label={m.ntp_close()}>
        ×
      </button>
    </div>
  </header>

  <div class="tabs" role="tablist">
    <button
      type="button"
      role="tab"
      class="tab"
      class:active={activeTab === "themes"}
      aria-selected={activeTab === "themes"}
      onclick={() => (activeTab = "themes")}
    >
      {m.ntp_tab_themes()}
    </button>
    <button
      type="button"
      role="tab"
      class="tab"
      class:active={activeTab === "gallery"}
      aria-selected={activeTab === "gallery"}
      onclick={() => (activeTab = "gallery")}
    >
      {m.ntp_tab_gallery()}
    </button>
    <button
      type="button"
      role="tab"
      class="tab"
      class:active={activeTab === "weather"}
      aria-selected={activeTab === "weather"}
      onclick={() => (activeTab = "weather")}
    >
      {m.ntp_tab_weather()}
    </button>
  </div>

  {#if statusError}
    <p class="error" role="alert">{statusError}</p>
  {/if}

  <div class="drawer-body">
    {#if activeTab === "themes"}
      <section class="block">
        <div class="block-head">
          <h3>{m.ntp_builtin_themes()}</h3>
          <button type="button" class="primary-btn" onclick={() => void importThemePack()}>
            {m.ntp_import_addon()}
          </button>
        </div>
        <div class="theme-grid">
          {#each installedThemes as theme (theme.id)}
            <div class="theme-card" class:selected={activeThemeId === theme.id}>
              <button type="button" class="theme-pick" onclick={() => void selectTheme(theme.id)}>
                <span
                  class="swatch"
                  style:background={`linear-gradient(${theme.gradientAngleDeg}deg, ${theme.gradientStops.join(", ")})`}
                ></span>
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
        </div>
      </section>

      <section class="block">
        <div class="block-head">
          <h3>{m.ntp_mit_catalog({ count: String(catalogTotal) })}</h3>
          <button
            type="button"
            class="chip"
            class:active={catalogFavOnly}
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

        <div class="chip-row">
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
          {#each [["all", "All"], ["dark", "Dark"], ["light", "Light"]] as const as [val, label] (val)}
            <button
              type="button"
              class="chip"
              class:active={catalogScene === val}
              onclick={() => {
                catalogScene = val;
                void loadCatalog(0, false);
              }}
            >
              {label}
            </button>
          {/each}
        </div>

        <div class="theme-grid">
          {#each catalogItems as item (item.id)}
            <div class="theme-card" class:selected={activeThemeId === item.id}>
              <button type="button" class="theme-pick" onclick={() => void selectTheme(item.id)}>
                <span
                  class="swatch"
                  style:background={`linear-gradient(155deg, ${item.gradientStops.join(", ")})`}
                ></span>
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
      <div class="chip-row">
        {#each [["local", m.ntp_gallery_local()], ["bing", m.ntp_gallery_bing()], ["wallhaven", m.ntp_gallery_wallhaven()], ["webp", m.ntp_gallery_webp()], ["gif", m.ntp_gallery_gif()]] as const as [sub, label] (sub)}
          <button
            type="button"
            class="chip"
            class:active={gallerySub === sub}
            onclick={() => void loadGallerySub(sub as GallerySub, 0, false)}
          >
            {label}
          </button>
        {/each}
      </div>

      {#if gallerySub === "local"}
        <section class="block">
          <div class="action-row">
            <button type="button" class="primary-btn" onclick={() => void pickLocalMedia()}>
              {m.ntp_pick_image_gif()}
            </button>
            {#if activeBgId}
              <button type="button" class="ghost-btn" onclick={() => void clearLocalMedia()}>
                {m.ntp_clear_background()}
              </button>
            {/if}
          </div>
          <p class="hint">
            {activeBgKind === "gif" ? m.ntp_gif_autopause_hint() : m.ntp_local_media_hint()}
          </p>

          <label class="slider-row">
            <span>{m.ntp_scrim_dim()} ({dimPct}%)</span>
            <input
              type="range"
              min="0"
              max="85"
              value={dimPct}
              onchange={(e) =>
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
              onchange={(e) =>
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
              onchange={(e) =>
                void preferences.set(
                  "ui.newtab-vignette-pct",
                  (e.currentTarget as HTMLInputElement).value,
                )}
            />
          </label>
        </section>
      {:else}
        {#if gallerySub === "bing"}
          <label class="toggle-row">
            <span>{m.ntp_bing_auto_daily()}</span>
            <input
              type="checkbox"
              checked={preferences.value("ui.newtab-bing-daily") === "true"}
              onchange={(e) =>
                void preferences.set(
                  "ui.newtab-bing-daily",
                  String((e.currentTarget as HTMLInputElement).checked),
                )}
            />
          </label>
        {:else if gallerySub === "wallhaven"}
          <input
            type="search"
            class="field"
            bind:value={wallhavenQuery}
            placeholder={m.ntp_wallhaven_search()}
            oninput={scheduleWallhaven}
          />
          <div class="chip-row">
            {#each ["all", "minimal", "dark", "nature", "scifi", "anime", "pixel", "architecture"] as cat (cat)}
              <button
                type="button"
                class="chip"
                class:active={wallhavenCategory === cat}
                onclick={() => {
                  wallhavenCategory = cat;
                  void loadGallerySub("wallhaven", 0, false);
                }}
              >
                {cat}
              </button>
            {/each}
          </div>
        {:else if gallerySub === "webp"}
          <div class="chip-row">
            {#each [["all", "All"], ["catppuccin", "Catppuccin"], ["nordic", "Nordic (MIT)"]] as const as [col, label] (col)}
              <button
                type="button"
                class="chip"
                class:active={curatedCollection === col}
                onclick={() => {
                  curatedCollection = col;
                  void loadGallerySub("webp", 0, false);
                }}
              >
                {label}
              </button>
            {/each}
          </div>
        {/if}

        {#if galleryLoading && galleryItems.length === 0}
          <p class="hint">{m.surface_loading()}</p>
        {:else}
          <div class="media-grid">
            {#each galleryItems as item (item.id)}
              {@const tKey = thumbKeys[item.id]}
              {@const tUrl = tKey ? startpageThumbUrl(tKey) : null}
              <article class="media-card">
                <div class="media-preview">
                  {#if tUrl}
                    <img src={tUrl} alt={item.title} loading="lazy" decoding="async" />
                  {:else if thumbTooLarge[item.id]}
                    <div class="media-fallback">
                      <span>GIF · {formatBytes(item.sizeBytes)}</span>
                    </div>
                  {:else}
                    <div class="media-fallback">
                      <span>{thumbLoading[item.id] ? "…" : item.isGif ? "GIF" : "HD"}</span>
                    </div>
                  {/if}
                  {#if item.isGif}
                    <span class="badge">GIF {formatBytes(item.sizeBytes)}</span>
                  {:else if item.resolution}
                    <span class="badge">{item.resolution}</span>
                  {/if}
                </div>
                <div class="media-meta">
                  <span class="media-title" title={item.copyright ?? item.title}>{item.title}</span>
                  <span class="media-source">{item.source}</span>
                  <button
                    type="button"
                    class="apply-btn"
                    disabled={applyingId !== null}
                    onclick={() => void applyGalleryItem(item)}
                  >
                    {applyingId === item.id ? "…" : m.ntp_apply()}
                  </button>
                </div>
              </article>
            {/each}
          </div>
          {#if galleryHasMore}
            <button
              type="button"
              class="load-more"
              disabled={galleryLoading}
              onclick={() => void loadGallerySub(gallerySub, galleryPage + 1, true)}
            >
              {galleryLoading ? "…" : m.ntp_load_more()}
            </button>
          {/if}
        {/if}
      {/if}
    {:else}
      <section class="block">
        <h3>{m.ntp_weather_title()}</h3>
        <label class="toggle-row">
          <span>{m.ntp_weather_show()}</span>
          <input
            type="checkbox"
            checked={preferences.value("ui.newtab-weather-enabled") !== "false"}
            onchange={(e) =>
              void preferences.set(
                "ui.newtab-weather-enabled",
                String((e.currentTarget as HTMLInputElement).checked),
              )}
          />
        </label>
        <label class="toggle-row">
          <span>{m.ntp_weather_atmosphere()}</span>
          <input
            type="checkbox"
            checked={preferences.value("ui.newtab-weather-atmosphere") === "true"}
            onchange={(e) =>
              void preferences.set(
                "ui.newtab-weather-atmosphere",
                String((e.currentTarget as HTMLInputElement).checked),
              )}
          />
        </label>
        <div class="action-row">
          <button
            type="button"
            class="chip"
            class:active={weatherUnit === "c"}
            onclick={() => void preferences.set("ui.newtab-weather-unit", "c")}
          >
            °C
          </button>
          <button
            type="button"
            class="chip"
            class:active={weatherUnit === "f"}
            onclick={() => void preferences.set("ui.newtab-weather-unit", "f")}
          >
            °F
          </button>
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

      <section class="block">
        <h3>{m.settings_newtab_content()}</h3>
        <label class="toggle-row">
          <span>{m.ntp_wordmark()}</span>
          <input
            type="checkbox"
            checked={preferences.value("ui.newtab-wordmark") !== "false"}
            onchange={(e) =>
              void preferences.set(
                "ui.newtab-wordmark",
                String((e.currentTarget as HTMLInputElement).checked),
              )}
          />
        </label>
        <label class="toggle-row">
          <span>{m.ntp_clock_label()}</span>
          <input
            type="checkbox"
            checked={preferences.value("ui.newtab-clock") !== "false"}
            onchange={(e) =>
              void preferences.set(
                "ui.newtab-clock",
                String((e.currentTarget as HTMLInputElement).checked),
              )}
          />
        </label>
        <label class="toggle-row">
          <span>{m.ntp_trackers_blocked()}</span>
          <input
            type="checkbox"
            checked={preferences.value("ui.newtab-trackers") !== "false"}
            onchange={(e) =>
              void preferences.set(
                "ui.newtab-trackers",
                String((e.currentTarget as HTMLInputElement).checked),
              )}
          />
        </label>
        <button type="button" class="ghost-btn" onclick={() => void resetAll()}>
          {m.ntp_reset()}
        </button>
      </section>
    {/if}
  </div>
</aside>

<style>
  .drawer {
    position: absolute;
    z-index: 25;
    inset-block: 12px;
    inset-inline-end: 12px;
    inline-size: min(400px, calc(100% - 24px));
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-panel);
    background: var(--color-surface);
    box-shadow: var(--shadow-overlay);
    color: var(--color-text);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .drawer-head {
    padding: 14px 16px 10px;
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

  .tabs {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 4px;
    padding: 8px 12px;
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
  }

  .tab.active {
    background: var(--color-fill-active);
    color: var(--color-text);
  }

  .drawer-body {
    flex: 1;
    overflow-y: auto;
    padding: 12px 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .block {
    display: flex;
    flex-direction: column;
    gap: 10px;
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
  }

  .theme-card.selected {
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
    display: block;
    inline-size: 100%;
    block-size: 38px;
    border-radius: var(--radius-inset);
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

  .chip-row,
  .action-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .chip,
  .ghost-btn,
  .primary-btn,
  .apply-btn,
  .load-more {
    block-size: var(--control-height);
    padding-inline: 10px;
    border: 0;
    border-radius: var(--radius-control-compact);
    background: var(--color-control);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-caption);
    font-weight: 500;
    cursor: default;
  }

  .chip.active,
  .primary-btn {
    background: var(--color-lit);
    color: var(--color-on-lit);
  }

  .ghost-btn:hover,
  .chip:hover,
  .apply-btn:hover,
  .load-more:hover {
    background: var(--color-control-hover);
  }

  .primary-btn:hover {
    background: var(--color-lit-hover);
  }

  .field {
    inline-size: 100%;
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
    border: 1px solid var(--color-border);
    border-radius: var(--radius-row);
    background: var(--color-fill);
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }

  .media-preview {
    position: relative;
    aspect-ratio: 16 / 9;
    background: var(--color-raised);
    overflow: hidden;
  }

  .media-preview img {
    inline-size: 100%;
    block-size: 100%;
    object-fit: cover;
    display: block;
  }

  .media-fallback {
    inline-size: 100%;
    block-size: 100%;
    display: grid;
    place-items: center;
    color: var(--color-faint);
    font-size: var(--text-caption);
  }

  .badge {
    position: absolute;
    inset-block-start: 4px;
    inset-inline-end: 4px;
    padding: 2px 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-surface);
    color: var(--color-text);
    font-size: var(--text-caption);
  }

  .media-meta {
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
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

  .slider-row,
  .toggle-row {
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

  .error {
    margin: 8px 14px 0;
    color: var(--color-danger);
    font-size: var(--text-caption);
  }
</style>
