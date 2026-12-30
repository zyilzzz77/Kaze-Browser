<script lang="ts">
  import { onMount, untrack, type Snippet } from "svelte";
  import { accountFoot, accountSession } from "$domain/account";
  import { Settings01Icon, Shield01Icon } from "@hugeicons/core-free-icons";
  import * as m from "$shared/i18n/messages";
  import {
    commands,
    type StartPageThemeView,
    type WeatherLocation,
    type WeatherSnapshot,
  } from "$shared/ipc/bindings";
  import { preferences } from "$domain/preferences";
  import { newTabImage, imageFailed } from "$session/newtab-background.svelte";
  import { tabs } from "$domain/tabs";
  import Icon from "$shared/ui/Icon";
  import IconButton from "$shared/ui/IconButton";
  import { greetingFor } from "../lib/greeting";
  import { clockFace, clockFormat, untilNextMinute } from "../lib/clock";
  import { readSystemClock, systemHour24 } from "../lib/system-clock.svelte";
  import { groundPath, notchShape, notchWidth } from "../lib/ground";
  import { layout, type Box, type HeroAlign, type HeroSize } from "../lib/layout";
  import { WORDMARK } from "$shared/lib/wordmark";
  import { reducedMotion } from "$shared/lib/motion";
  import {
    PICTURE,
    placeSky,
    placeSkyInWindow,
    scene as skyScene,
    seen,
    skyFrost,
    SkyPrint,
    type Scene,
  } from "$shared/sky";
  import { IS_WINDOWS } from "$shared/platform";
  import NewTabAccount from "./NewTabAccount.svelte";
  import {
    formatTemp,
    parseStoredLocation,
    sanitizeHeroText,
    weatherGlyph,
    weatherLabel,
    type HeroFont,
    type StartPagePreview,
    type TempUnit,
    type WeatherGlass,
    type WeatherSize,
  } from "../lib/weather";

  let {
    search,
    oncustomize,
    onaccount,
    ontasks,
    ontime,
  }: {
    /** The field that hangs in the notch. */
    search: Snippet;
    /** Opens this page's settings. */
    oncustomize?: () => void;
    /** Opens the account in Settings, or straight onto buying credits. */
    onaccount?: (intent: "account" | "credits") => void;
    /** Opens Tasks. */
    ontasks?: () => void;
    /** Opens Time. */
    ontime?: () => void;
  } = $props();

  let width = $state(0);
  let height = $state(0);
  let now = $state(new Date());
  let blocked = $state<number | null>(null);
  let customizeOpen = $state(false);
  let weatherPopoverOpen = $state(false);
  let activeTheme = $state<StartPageThemeView | null>(null);
  let previewState = $state<StartPagePreview>(null);
  let weatherSnapshot = $state<WeatherSnapshot | null>(null);
  let weatherLoading = $state(false);
  let weatherError = $state("");
  let bgFailedKey = $state("");

  // Retained for caller compatibility after Work mode removal.
  $effect(() => {
    void ontasks;
    void ontime;
  });

  let incognito = $derived(tabs.profile()?.kind === "incognito");
  const account = accountFoot({ private: () => incognito });
  let showAccount = $derived(!!onaccount && account.available);
  let signInWidth = $state(0);
  let nameWidth = $state(0);
  let named = $derived(width >= 1100);
  let profile = $derived(tabs.profile()?.id ?? null);
  let picture = $derived(newTabImage());
  let savedBgId = $derived(
    preferences.value("ui.newtab-background") === "media"
      ? preferences.value("ui.newtab-bg-id")
      : "",
  );
  let savedBgIsGif = $derived(preferences.value("ui.newtab-bg-kind") === "gif");
  let themeId = $derived(preferences.value("ui.newtab-theme") || "midnight-clouds");
  let dimPct = $derived(Number(preferences.value("ui.newtab-dim-pct")) || 0);
  let blurPx = $derived(Number(preferences.value("ui.newtab-blur-px")) || 0);
  let vignettePct = $derived(Number(preferences.value("ui.newtab-vignette-pct")) || 0);

  // Ephemeral live preview overrides rendered canvas without touching saved preferences or disk.
  let effectiveTheme = $derived(
    previewState?.kind === "theme"
      ? previewState.theme
      : previewState?.kind === "media"
        ? null
        : activeTheme,
  );
  let previewMediaSrc = $derived(
    previewState?.kind === "media" && !previewState.localBgId
      ? (previewState.previewSrc ?? "")
      : "",
  );
  let effectiveBgId = $derived(
    previewState?.kind === "theme"
      ? ""
      : previewState?.kind === "media"
        ? (previewState.localBgId ?? "")
        : savedBgId,
  );
  let effectiveBgIsGif = $derived(
    previewState?.kind === "media" ? previewState.isGif : savedBgIsGif,
  );

  let addonMedia = $derived(
    effectiveTheme?.backgroundKind === "addon_media" &&
      effectiveTheme.addonPackId &&
      effectiveTheme.addonAssetFile
      ? {
          packId: effectiveTheme.addonPackId,
          assetFile: effectiveTheme.addonAssetFile,
          isGif: effectiveTheme.addonAssetIsGif,
        }
      : null,
  );
  let hasStartpageMedia = $derived(
    previewMediaSrc.length > 0 ||
      (effectiveBgId.length > 0 && bgFailedKey !== effectiveBgId) ||
      (addonMedia !== null && bgFailedKey !== addonMedia.packId),
  );
  let effectivePicture = $derived(previewState !== null ? null : picture);
  let useGradientTheme = $derived(
    !effectivePicture &&
      !hasStartpageMedia &&
      effectiveTheme !== null &&
      effectiveTheme.backgroundKind === "gradient" &&
      effectiveTheme.gradientStops.length >= 2,
  );
  let useSky = $derived(!effectivePicture && !hasStartpageMedia && !useGradientTheme);
  let showWeatherAtmosphere = $derived(
    previewState?.kind === "theme"
      ? previewState.theme.weatherAtmosphere
      : preferences.value("ui.newtab-weather-atmosphere") === "true" ||
          themeId === "dynamic-weather-sky" ||
          activeTheme?.weatherAtmosphere === true,
  );
  let background = $derived.by(() => {
    if (hasStartpageMedia || effectivePicture) {
      return import("./CustomBackground.svelte").catch(() => {
        if (effectivePicture) imageFailed(effectivePicture.key);
        if (effectiveBgId) bgFailedKey = effectiveBgId;
        return null;
      });
    }
    return null;
  });
  let atmosphereModule = $derived.by(() =>
    showWeatherAtmosphere ? import("./WeatherAtmosphere.svelte").catch(() => null) : null,
  );
  let customizeModule = $derived.by(() =>
    customizeOpen ? import("./StartPageCustomizeDrawer.svelte").catch(() => null) : null,
  );
  let weatherPopoverModule = $derived.by(() =>
    weatherPopoverOpen ? import("./WeatherDetailPopover.svelte").catch(() => null) : null,
  );

  // Hero & Weather Layout Preferences (Pure-Rust persisted & cloud synced)
  let showWordmark = $derived(preferences.value("ui.newtab-wordmark") !== "false");
  let heroMode = $derived(
    preferences.value("ui.newtab-hero-mode") === "custom" ? "custom" : "wordmark",
  );
  let heroText = $derived.by(() => {
    const clean = sanitizeHeroText(preferences.value("ui.newtab-hero-text"));
    return clean.length > 0 ? clean : "KAZE";
  });
  let heroFont = $derived.by((): HeroFont => {
    const raw = preferences.value("ui.newtab-hero-font");
    if (
      raw === "sans" ||
      raw === "serif" ||
      raw === "mono" ||
      raw === "rounded" ||
      raw === "pixel"
    ) {
      return raw;
    }
    return "zephium";
  });
  let heroAlign = $derived.by((): HeroAlign => {
    const raw = preferences.value("ui.newtab-hero-align");
    return raw === "left" || raw === "right" ? raw : "center";
  });
  let heroOffsetPct = $derived.by(() => {
    const n = Number(preferences.value("ui.newtab-hero-offset"));
    return Number.isFinite(n) ? Math.max(-35, Math.min(35, Math.round(n))) : 0;
  });
  let heroSize = $derived.by((): HeroSize => {
    const raw = preferences.value("ui.newtab-hero-size");
    return raw === "s" || raw === "l" ? raw : "m";
  });
  let clockAlign = $derived(
    preferences.value("ui.newtab-clock-align") === "center" ? "center" : "follow",
  );
  let showTrackers = $derived(preferences.value("ui.newtab-trackers") !== "false");
  let showGreeting = $derived(preferences.value("ui.newtab-greeting") === "true");
  let showClock = $derived(preferences.value("ui.newtab-clock") === "true");
  let showWeather = $derived(
    !incognito && preferences.value("ui.newtab-weather-enabled") !== "false",
  );
  let showWhenRow = $derived(showClock || showWeather);
  let weatherUnit = $derived(
    (preferences.value("ui.newtab-weather-unit") === "f" ? "f" : "c") as TempUnit,
  );
  let weatherSize = $derived.by((): WeatherSize => {
    const raw = preferences.value("ui.newtab-weather-size");
    return raw === "compact" || raw === "large" ? raw : "regular";
  });
  let weatherGlass = $derived.by((): WeatherGlass => {
    const raw = preferences.value("ui.newtab-weather-glass");
    return raw === "minimal" || raw === "frosted" ? raw : "liquid";
  });
  let weatherLocation = $derived(
    parseStoredLocation(preferences.value("ui.newtab-weather-location")),
  );

  // Resolve non-default themes lazily once when selected.
  $effect(() => {
    const id = themeId;
    if (id === "midnight-clouds") {
      activeTheme = null;
      return;
    }
    let live = true;
    void commands
      .startpageResolveTheme(id)
      .then((resolved) => {
        if (live) activeTheme = resolved;
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  });

  // Fetch local weather strictly on-demand when Start Page is visible (30-min Rust cache).
  async function refreshWeather(loc: WeatherLocation, force: boolean) {
    weatherLoading = true;
    weatherError = "";
    try {
      const res = await commands.weatherGetCurrent(loc, force);
      if (res?.snapshot) weatherSnapshot = res.snapshot;
      if (res?.error) weatherError = res.error;
    } catch {
      weatherError = "Weather unavailable";
    } finally {
      weatherLoading = false;
    }
  }

  $effect(() => {
    const loc = weatherLocation;
    if (!showWeather || !loc || document.visibilityState !== "visible") return;
    void refreshWeather(loc, false);
  });

  let firstName = $derived((tabs.profile()?.name ?? "").trim().split(/\s+/u)[0] ?? "");
  let greeting = $derived.by(() => {
    const words = greetingFor(now);
    const named = !incognito && preferences.value("ui.newtab-name") === "true" && firstName;
    return named ? m.ntp_greeting_named({ greeting: words, name: firstName }) : words;
  });
  let clockSetting = $derived(clockFormat(preferences.value("ui.newtab-clock-format")));
  let face = $derived(clockFace(now, clockSetting, undefined, systemHour24()));
  $effect(() => {
    if (!showClock || clockSetting !== "system") return;
    void readSystemClock();
    const reread = () => void readSystemClock();
    window.addEventListener("focus", reread);
    return () => window.removeEventListener("focus", reread);
  });
  let date = $derived(
    new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(
      now,
    ),
  );
  const number = new Intl.NumberFormat();

  // Precomputed 64x32 Snell optical rim displacement map (IOR 1.5, squircle
  // profile pow(1 - (1 - t)^4, 0.25), strictly neutral rgb(128,128,0) interior).
  const SNELL_MAP_URI =
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAAAgCAIAAAAt/+nTAAAC2UlEQVR42tWYTUsbURSGn3sniYolQh1QhIaEMN1FkGz6G7oL2fhz/DluxHU3Xbgvgq7aIhMsiAmmVO3E3Dv3o4vMiN8fC9PMWc0wd/E+57wzc+8rtrZ4tsJNkh5pgk3xvG15sGXSRZI64fbz60tPPIu69A9QF/z5gjN4h39r+SAgEEhJ+TtqBVWlv06080qAdod4n19fMTqTjp+G+msGRIYR/OXDGb/rxBu0d18G0GzxYw91hU1xN6VPCwAQIkMJDELzTvFxj6MWzcO7K+Wd+1qD0x7jS4zKbePAT1V91iyPcAiHNJQU85es9jhuPAnQqDEcoMfYa8dPWfdDJMIjHIGhMmZ5QFx7BKDV5GyI1liLc9Nz/Isc5ZGOwFLRhEMOm/cAOm1OBqhc/WzWhGFOszZgt30bYD/mSmHtbDX+wVEElgXFRnwDoBtxPiK1OF8AAOkpW5ZG7EQ5wEEfbbIvZgHKIx0Vw3o/B7hQGIcviH4BAkqOqgKQmyG6COa5b6SKZTtE9pKs/cWqyRDqCaUkzdrvC6VeeCQspsjUFsk8d4xUtkgcBS6HLFtEMSfgPalFLqbIyYapQNLBe5wnSZH1hJIrkvprBuPoJQThZ5ZSlMSBF4Uxj/Ukhk9VJFBV2RBEUfwDxnGh8q3Eep+KQRZnL+Qc2nBwvRfaiVgaUbbZ2zzj5nGe1HI+ohvdOA9sxCwoAlsAAGu5UuzHtw80u23WBsxpAouc1V+bc1iL0pwM6LTvnYkPm4RDKjnDTI3C+0y91pwNaTUfSSXiGssDKmMCg5gwzEAq4T3eYQ16zHBAo/ZkLnTcYLXH/CUlhTRZMvO/cqFJKuUMRjG+5LRHrfGCZO6oRXuXeIPREqaCK4EEMdXfnM8BnMFoRufE+7Q7vDQb/dYBiHbor6Oq2BxjOgw+l2416oL+AVGX93VenU7/7GYX4TZJnXQRW2Ya8XpKmpD0CDeZW6EaPbX+H1zonHblYaDOAAAAAElFTkSuQmCC";

  let docVisible = $state(
    typeof document === "undefined" ? true : document.visibilityState === "visible",
  );
  let reduceTransparency = $state(
    typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-transparency: reduce)").matches,
  );
  let reduceMotionSys = $state(
    typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
  $effect(() => {
    const onVis = () => {
      docVisible = document.visibilityState === "visible";
    };
    const mTrans = window.matchMedia("(prefers-reduced-transparency: reduce)");
    const mMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
    const onTrans = () => {
      reduceTransparency = mTrans.matches;
    };
    const onMotion = () => {
      reduceMotionSys = mMotion.matches;
    };
    document.addEventListener("visibilitychange", onVis);
    mTrans.addEventListener("change", onTrans);
    mMotion.addEventListener("change", onMotion);
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      mTrans.removeEventListener("change", onTrans);
      mMotion.removeEventListener("change", onMotion);
    };
  });

  let snellActive = $derived(
    docVisible &&
      !reduceTransparency &&
      !reduceMotionSys &&
      preferences.value("ui.reduce-motion") !== "true" &&
      preferences.value("ui.surface-style") === "liquid_glass" &&
      preferences.value("ui.glass-refraction") !== "false",
  );

  let figures = $derived(incognito ? [] : [...(showTrackers ? ["trackers"] : [])]);

  $effect(() => {
    const owner = profile;
    void now;
    if (!owner || incognito || !showTrackers) {
      blocked = null;
      return;
    }
    let live = true;
    void commands.blockerStats(owner).then(
      (result) => {
        if (live) blocked = result.status === "ok" ? result.data.today : null;
      },
      () => {},
    );
    return () => {
      live = false;
    };
  });
  let controls = $derived([
    ...(showAccount
      ? [account.signedIn ? (nameWidth > 0 ? nameWidth + 48 : 32) : Math.max(32, signInWidth)]
      : []),
    ...(oncustomize ? [32] : []),
  ]);
  let page = $derived(
    layout(width, height, {
      controls,
      clock: showWhenRow,
      wordmark: showWordmark,
      heroAlign,
      heroOffsetPct,
      heroSize,
    }),
  );

  // Horizontal alignment & offset for `.when` row (follows Hero or stays centered).
  let whenJustify = $derived(
    clockAlign === "center"
      ? "center"
      : heroAlign === "left"
        ? "flex-start"
        : heroAlign === "right"
          ? "flex-end"
          : "center",
  );
  let whenOffsetPx = $derived(
    clockAlign === "center" || width <= 0
      ? 0
      : Math.round(Math.max(-width * 0.25, Math.min(width * 0.25, (width * heroOffsetPct) / 100))),
  );
  let heroFontFamily = $derived(`var(--font-hero-${heroFont})`);

  let quiet = $derived.by(() => {
    const top = page.mark.y;
    const bottom = page.when === null ? top + page.mark.h : page.when + 20;
    if (bottom <= top) return null;
    const ry = (bottom - top) * 1.4 + 24;
    return {
      x: page.mark.x + page.mark.w / 2,
      y: (top + bottom) / 2,
      rx: Math.max(page.mark.w, 320) * 0.85,
      ry,
    };
  });
  const at = ({ x, y, w, h }: Box) => `left:${x}px;top:${y}px;width:${w}px;height:${h}px`;

  let caption = $state({ height: 0, duration: 0 });
  $effect(() => {
    if (!IS_WINDOWS) return;
    const moved = (event: Event) => {
      const detail = (event as CustomEvent<{ shown?: boolean; height?: number; duration?: number }>)
        .detail;
      if (typeof detail?.shown !== "boolean") return;
      caption = {
        height: detail.shown ? Math.max(0, Number(detail.height) || 0) : 0,
        duration: Math.max(0, Number(detail.duration) || 0),
      };
    };
    window.addEventListener("zephium:caption", moved);
    void commands.captionReplay().catch(() => {});
    return () => window.removeEventListener("zephium:caption", moved);
  });
  const CAPTION_TUCK = 1;
  const stepDown = (box: Box) =>
    caption.height > 0 ? Math.max(0, caption.height - CAPTION_TUCK - box.y) : 0;

  let scene = $derived(skyScene());
  const arriving = !seen(untrack(() => scene));
  let shown = $state<Scene | null>(seen(untrack(() => scene)) ? untrack(() => scene) : null);

  let sky = $derived(placeSky(width, page.horizon));
  let section = $state<HTMLElement>();
  $effect(() => {
    if (!useSky) return;
    const { y, h } = sky;
    const pageHeight = height;
    void width;
    if (!section || h <= 0) return;
    let left = 0;
    let top = 0;
    for (let at: HTMLElement | null = section; at; at = at.offsetParent as HTMLElement | null) {
      left += at.offsetLeft;
      top += at.offsetTop;
    }
    placeSkyInWindow({ left, top, height: pageHeight, y, h });
  });
  const id = $props.id();
  let ground = $derived(groundPath(width, height, page.notch));
  let lip = $derived(notchShape(width, height, page.notch));
  let fieldWidth = $derived(notchWidth(width, page.notch));
  let letters = $derived(
    `scale(${page.mark.w / WORDMARK.width}) ` +
      `translate(${-WORDMARK.x} ${-WORDMARK.y}) scale(${WORDMARK.scaleX} ${WORDMARK.scaleY})`,
  );
  const glint = arriving && !reducedMotion();

  function closeCustomize() {
    previewState = null;
    customizeOpen = false;
  }

  onMount(() => {
    void accountSession.retain();
    return () => accountSession.release();
  });

  onMount(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    function update() {
      now = new Date();
      clearTimeout(timer);
      if (document.visibilityState === "visible")
        timer = setTimeout(update, untilNextMinute(Date.now()));
    }
    function visibility() {
      clearTimeout(timer);
      if (document.visibilityState === "visible") update();
    }
    update();
    document.addEventListener("visibilitychange", visibility);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", visibility);
    };
  });
</script>

<section
  bind:this={section}
  class="newtab"
  class:stacked={page.fieldTop > 0}
  class:arriving={useSky && arriving}
  class:entering={useSky && !arriving}
  class:custom={!useSky}
  data-scene={scene}
  data-ready={!useSky || shown === scene}
  aria-label={m.new_tab()}
  style:--sky-frost={useSky && skyFrost(scene) ? `url("${skyFrost(scene)}")` : undefined}
  style:--sky-frost-size={`${width}px ${height}px`}
  style:--sky-frost-x={`${-(width - fieldWidth) / 2}px`}
  style:--sky-frost-y={`${-page.notch.height}px`}
  bind:clientWidth={width}
  bind:clientHeight={height}
>
  {#if ground}<div
      class="page"
      aria-hidden="true"
      style:clip-path={`path(evenodd, "${ground}")`}
      style:background={useGradientTheme && effectiveTheme
        ? `linear-gradient(${effectiveTheme.gradientAngleDeg}deg, ${effectiveTheme.gradientStops.join(", ")})`
        : undefined}
    >
      {#if (hasStartpageMedia || effectivePicture) && width > 0 && height > 0}
        {#key previewMediaSrc || effectiveBgId || addonMedia?.packId || effectivePicture?.key}
          {#await background then loaded}
            {#if loaded}<loaded.default
                profile={effectivePicture?.profile ?? ""}
                digest={effectivePicture?.digest ?? ""}
                bgId={effectiveBgId}
                previewSrc={previewMediaSrc}
                addonPackId={addonMedia?.packId ?? ""}
                addonAssetFile={addonMedia?.assetFile ?? ""}
                isGif={addonMedia ? addonMedia.isGif : effectiveBgIsGif}
                {width}
                {height}
                dim={preferences.value("ui.newtab-dim") === "true"}
                {dimPct}
                {blurPx}
                {vignettePct}
                onfailure={() => {
                  if (effectivePicture) imageFailed(effectivePicture.key);
                  if (effectiveBgId) bgFailedKey = effectiveBgId;
                  if (addonMedia) bgFailedKey = addonMedia.packId;
                }}
              />{/if}
          {/await}
        {/key}
      {:else if useSky && width > 0 && height > 0}<div class="sky">
          <SkyPrint
            {scene}
            {width}
            {height}
            {sky}
            horizon={page.horizon}
            pictureHorizon={PICTURE.horizon}
            {quiet}
            onready={(printed) => (shown = printed)}
          />
        </div>{/if}
      {#if showWeatherAtmosphere && atmosphereModule}
        {#await atmosphereModule then loaded}
          {#if loaded}
            <loaded.default
              atmosphere={weatherSnapshot?.atmosphere ?? "cloudy"}
              isDay={weatherSnapshot?.isDay ?? scene === "day"}
            />
          {/if}
        {/await}
      {/if}
    </div>{/if}

  {#if snellActive}
    <svg class="snell-defs" width="0" height="0" aria-hidden="true">
      <defs>
        <filter
          id="kaze-snell-rim"
          x="0%"
          y="0%"
          width="100%"
          height="100%"
          color-interpolation-filters="sRGB"
        >
          <feImage
            href={SNELL_MAP_URI}
            x="0"
            y="0"
            width="100%"
            height="100%"
            preserveAspectRatio="none"
            result="snellMap"
          />
          <feDisplacementMap
            in="SourceGraphic"
            in2="snellMap"
            scale="5"
            xChannelSelector="R"
            yChannelSelector="G"
          />
        </filter>
      </defs>
    </svg>
  {/if}

  {#if customizeOpen}
    <button type="button" class="drawer-scrim" aria-label={m.ntp_close()} onclick={closeCustomize}
    ></button>
  {/if}

  {#if useSky}<svg class="rim" aria-hidden="true" style:height={`${page.notch.height + 1}px`}>
      <defs>
        <linearGradient id={`${id}-lip`} x1="0" y1="1" x2="0" y2="0">
          <stop offset="0" class="lip" />
          <stop offset="0.6" class="lip" stop-opacity="0" />
        </linearGradient>
      </defs>
      <path d={lip} stroke={`url(#${id}-lip)`} />
    </svg>
  {/if}

  <!-- Hero: either the default KAZE SVG wordmark or user-customized hero text. -->
  {#if showWordmark}
    {#if heroMode === "custom"}
      <div
        class="mark custom-hero"
        data-hero-font={heroFont}
        data-hero-size={heroSize}
        data-hero-align={heroAlign}
        style={at(page.mark)}
        style:font-family={heroFontFamily}
      >
        <span class="custom-hero-text">{heroText}</span>
      </div>
    {:else}
      <svg class="mark" role="img" aria-label="Kaze" style={at(page.mark)}>
        <defs>
          <path id={`${id}-letters`} d={WORDMARK.d} transform={letters} />
          {#if glint && useSky}<linearGradient
              id={`${id}-glint`}
              gradientUnits="userSpaceOnUse"
              x1={-page.mark.h * 3}
              x2="0"
              y1="0"
              y2={page.mark.h}
            >
              <stop offset="0" class="glint" stop-opacity="0" />
              <stop offset="0.5" class="glint" />
              <stop offset="1" class="glint" stop-opacity="0" />
              <animateTransform
                attributeName="gradientTransform"
                type="translate"
                from="0 0"
                to={`${page.mark.w + page.mark.h * 3} 0`}
                begin="0.5s"
                dur="1.3s"
                calcMode="spline"
                keyTimes="0;1"
                keySplines="0.3 0 0.2 1"
                fill="freeze"
              />
            </linearGradient>{/if}
        </defs>
        <use class="name" href={`#${id}-letters`} />
        {#if glint && useSky}<use href={`#${id}-letters`} fill={`url(#${id}-glint)`} />{/if}
      </svg>
    {/if}
  {/if}

  <div
    class="drag"
    data-tauri-drag-region
    aria-hidden="true"
    style:height={`${page.notch.height}px`}
  ></div>

  <div
    class="field"
    data-snell={snellActive ? "true" : undefined}
    style:width={`${fieldWidth}px`}
    style:top={`${page.fieldTop}px`}
    style:height={`${page.notch.height - page.fieldTop}px`}
  >
    {@render search()}
  </div>

  {#if showGreeting}
    <p class="greeting" style:bottom={`${height - page.mark.y + 18}px`}>
      {greeting}
    </p>
  {/if}

  {#if page.when !== null}
    <div
      class="when"
      style:top={`${page.when}px`}
      style:justify-content={whenJustify}
      style:padding-inline={clockAlign === "center" ? "20px" : "min(48px, 6%)"}
      style:translate={whenOffsetPx !== 0 ? `${whenOffsetPx}px 0` : undefined}
    >
      {#if showClock}
        <time class="time" datetime={now.toISOString()}>
          {#if face.period !== null && face.periodLeading}<span class="period">
              {`${face.period} `}
            </span>{/if}{face.time}{#if face.period !== null && !face.periodLeading}<span
              class="period"
            >
              {` ${face.period}`}
            </span>{/if}
        </time><span class="date">{date}</span>
      {/if}
      {#if showWeather}
        <button
          type="button"
          class="weather-pill"
          data-snell={snellActive ? "true" : undefined}
          data-size={weatherSize}
          data-glass={weatherGlass}
          onclick={() => (weatherPopoverOpen = !weatherPopoverOpen)}
        >
          {#if weatherSnapshot}
            <span class="weather-glyph" aria-hidden="true">
              {weatherGlyph(weatherSnapshot.atmosphere, weatherSnapshot.isDay)}
            </span>
            <span class="weather-temp">
              {formatTemp(weatherSnapshot.temperatureC, weatherUnit)}
            </span>
            <span class="weather-label">{weatherLabel(weatherSnapshot)}</span>
            <span class="weather-city">{weatherSnapshot.location.name}</span>
          {:else}
            <span class="weather-city">{weatherLocation?.name ?? m.ntp_weather_choose_city()}</span>
          {/if}
        </button>
      {/if}
    </div>
  {/if}

  {#if weatherPopoverOpen && weatherPopoverModule}
    <div class="weather-anchor" style:top={`${(page.when ?? page.horizon) + 38}px`}>
      {#await weatherPopoverModule then loaded}
        {#if loaded}
          <loaded.default
            snapshot={weatherSnapshot}
            location={weatherLocation}
            unit={weatherUnit}
            loading={weatherLoading}
            error={weatherError}
            onrefresh={() => {
              if (weatherLocation) void refreshWeather(weatherLocation, true);
            }}
            onselectlocation={(loc) => void refreshWeather(loc, true)}
            onclose={() => (weatherPopoverOpen = false)}
          />
        {/if}
      {/await}
    </div>
  {/if}

  {#if showAccount && onaccount && page.controls[0]}
    <div
      class="control"
      style={at(page.controls[0])}
      style:translate={`0 ${stepDown(page.controls[0])}px`}
      style:transition-duration={`${caption.duration}ms`}
    >
      <NewTabAccount {account} {onaccount} {named} bind:signInWidth bind:nameWidth />
    </div>
  {/if}
  {#if oncustomize && page.controls.at(-1)}
    <div
      class="control"
      style={at(page.controls.at(-1)!)}
      style:translate={`0 ${stepDown(page.controls.at(-1)!)}px`}
      style:transition-duration={`${caption.duration}ms`}
    >
      <IconButton
        icon={Settings01Icon}
        label={m.settings_customize_newtab()}
        shape="circle"
        size={16}
        buttonSize={32}
        onclick={() => {
          if (customizeOpen) closeCustomize();
          else customizeOpen = true;
        }}
      />
    </div>
  {/if}

  {#if customizeOpen && customizeModule}
    {#await customizeModule then loaded}
      {#if loaded}
        <loaded.default
          preview={previewState}
          onpreview={(next) => (previewState = next)}
          onclose={closeCustomize}
          onthemechange={(theme) => (activeTheme = theme)}
          onweatherlocation={(loc) => void refreshWeather(loc, true)}
          onopensettings={oncustomize
            ? () => {
                closeCustomize();
                oncustomize?.();
              }
            : undefined}
        />
      {/if}
    {/await}
  {/if}

  {#if incognito}
    <p class="note">{m.ntp_private()}</p>
  {:else if figures.length}
    <div class="figures">
      {#each figures as figure (figure)}
        {#if figure === "trackers"}
          <div class="figure" data-snell={snellActive ? "true" : undefined}>
            <Icon icon={Shield01Icon} size={14} /><span class="name">
              {m.ntp_trackers_blocked()}
            </span><span class="value">{number.format(blocked ?? 0)}</span>
          </div>
        {/if}
      {/each}
    </div>
  {/if}
</section>

<style>
  .newtab {
    --sky-paper: var(--sky-day-paper);
    --sky-shadow: var(--sky-day-shadow);
    --sky-ink: var(--sky-day-ink);
    --sky-name: var(--sky-day-name);
    --sky-type-edge: var(--sky-day-type-edge);
    --sky-type-halo: var(--sky-day-type-halo);
    --sky-lip: var(--sky-day-lip);
    --disc-fill: var(--sky-day-disc-fill);
    --disc-rim: var(--sky-day-disc-rim);
    --sky-card: var(--sky-day-card);
    --sky-card-rim: var(--sky-day-card-rim);
    --sky-card-edge: var(--sky-day-card-edge);
    --sky-edge: var(--sky-day-edge);
    --sky-edge-half: var(--sky-day-edge-half);
    --sky-edge-faint: var(--sky-day-edge-faint);

    position: relative;
    block-size: 100%;
    overflow: hidden;
    background: var(--color-chrome);
    isolation: isolate;
    container: newtab / inline-size;
  }

  .newtab[data-scene="night"] {
    --sky-paper: var(--sky-night-paper);
    --sky-shadow: var(--sky-night-shadow);
    --sky-ink: var(--sky-night-ink);
    --sky-name: var(--sky-night-name);
    --sky-type-edge: var(--sky-night-type-edge);
    --sky-type-halo: var(--sky-night-type-halo);
    --sky-lip: var(--sky-night-lip);
    --disc-fill: var(--sky-night-disc-fill);
    --disc-rim: var(--sky-night-disc-rim);
    --sky-card: var(--sky-night-card);
    --sky-card-rim: var(--sky-night-card-rim);
    --sky-card-edge: var(--sky-night-card-edge);
    --sky-edge: var(--sky-night-edge);
    --sky-edge-half: var(--sky-night-edge-half);
    --sky-edge-faint: var(--sky-night-edge-faint);
  }

  :global(:root:not([data-material="none"])[data-material]) .newtab {
    background: transparent;
  }

  .newtab.custom {
    --sky-card: var(--color-field);
    --sky-card-rim: var(--color-border);
    --sky-card-edge: var(--color-border);
    --disc-fill: var(--color-surface);
    --sky-shadow: var(--newtab-image-dim);
    --sky-ink: var(--sky-night-ink);
    --sky-name: var(--sky-night-name);
    --sky-type-edge: var(--newtab-image-dim);
    --sky-type-halo: var(--newtab-image-dim);
    --disc-rim: var(--color-border);
  }

  .page,
  .sky {
    position: absolute;
    inset: 0;
  }

  .page {
    background: var(--sky-paper);
  }

  .drawer-scrim {
    position: absolute;
    z-index: 22;
    inset: 0;
    border: 0;
    padding: 0;
    background: transparent;
    cursor: default;
  }

  .newtab:not(.custom) .page::after {
    position: absolute;
    inset: 0;
    background: linear-gradient(
      to right,
      var(--sky-edge) 0,
      var(--sky-edge-half) 2.5%,
      var(--sky-edge-faint) 5.5%,
      transparent 9%,
      transparent 91%,
      var(--sky-edge-faint) 94.5%,
      var(--sky-edge-half) 97.5%,
      var(--sky-edge) 100%
    );
    content: "";
    pointer-events: none;
  }

  .sky {
    background-repeat: no-repeat;
  }

  .rim {
    position: absolute;
    inset-block-start: 0;
    inset-inline: 0;
    inline-size: 100%;
    pointer-events: none;
  }

  .rim path {
    fill: none;
    stroke-width: 1;
  }

  .lip {
    stop-color: var(--sky-lip);
  }

  .mark {
    position: absolute;
    overflow: visible;
    pointer-events: none;
  }

  .custom-hero {
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--sky-name);
    text-shadow:
      0 0 1px var(--sky-type-edge),
      0 2px 8px var(--sky-type-edge),
      0 2px 20px var(--sky-type-halo);
  }

  .custom-hero[data-hero-align="left"] {
    justify-content: flex-start;
  }

  .custom-hero[data-hero-align="right"] {
    justify-content: flex-end;
  }

  .custom-hero-text {
    font-size: clamp(28px, 5.2cqi, 64px);
    font-weight: 700;
    line-height: 1.05;
    letter-spacing: -0.025em;
    max-inline-size: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .custom-hero[data-hero-size="s"] .custom-hero-text {
    font-size: clamp(22px, 3.8cqi, 46px);
  }

  .custom-hero[data-hero-size="l"] .custom-hero-text {
    font-size: clamp(34px, 6.4cqi, 78px);
  }

  .custom-hero[data-hero-font="serif"] .custom-hero-text {
    font-weight: 600;
    letter-spacing: -0.015em;
  }

  .custom-hero[data-hero-font="mono"] .custom-hero-text {
    font-weight: 600;
    letter-spacing: 0.02em;
  }

  .custom-hero[data-hero-font="pixel"] .custom-hero-text {
    font-weight: 700;
    letter-spacing: 0.14em;
    text-transform: uppercase;
  }

  .name {
    fill: var(--sky-name);
  }

  .glint {
    stop-color: var(--sky-glint);
  }

  .drag {
    position: absolute;
    z-index: 1;
    inset-block-start: 0;
    inset-inline: 0;
  }

  .field {
    position: absolute;
    z-index: 2;
    inset-inline: 0;
    margin-inline: auto;
  }

  .greeting,
  .when {
    position: absolute;
    inset-inline: 0;
    margin: 0 auto;
    color: var(--sky-ink);
    text-align: center;
    text-shadow:
      0 0 1px var(--sky-type-edge),
      0 1px 5px var(--sky-type-edge),
      0 1px 18px var(--sky-type-halo);
    pointer-events: none;
  }

  .greeting {
    font-size: 11.5px;
    font-weight: 600;
    line-height: 16px;
    letter-spacing: 0.18em;
    text-transform: uppercase;
    opacity: 0.86;
  }

  .when {
    box-sizing: border-box;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 6px 8px;
    font-size: 16px;
    line-height: 20px;
  }

  .time {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    letter-spacing: 0.01em;
  }

  .period {
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.08em;
    opacity: 0.86;
  }

  .date {
    font-weight: 400;
    opacity: 0.86;
  }

  .date::before {
    content: "";
    display: inline-block;
    inline-size: 3px;
    block-size: 3px;
    margin-inline-end: 8px;
    border-radius: var(--radius-capsule);
    background: currentcolor;
    vertical-align: middle;
    opacity: 0.6;
  }

  /* Liquid Glass Weather Pill: smoked-dark translucent glass + top specular rim
     for effortless white-ink contrast over both bright daytime skies and dark art. */
  .weather-pill {
    pointer-events: auto;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-inline-size: min(360px, calc(100cqi - 32px));
    margin-inline-start: 4px;
    padding: 4px 12px;
    border: 0;
    border-radius: var(--radius-capsule);
    background: var(--weather-glass-fill);
    backdrop-filter: blur(18px) saturate(165%);
    box-shadow:
      inset 0 1px 0 var(--weather-glass-specular),
      inset 0 0 0 1px var(--weather-glass-rim),
      0 2px 3px var(--weather-glass-depth);
    color: var(--weather-glass-ink);
    text-shadow: var(--weather-glass-text-shadow);
    font: inherit;
    font-size: var(--text-body);
    font-weight: 500;
    line-height: 1.25;
    cursor: default;
    transition: background-color var(--motion-instant) var(--ease-smooth);
  }

  .weather-pill:hover {
    background: var(--weather-glass-fill-hover);
  }

  .weather-pill:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: 2px;
  }

  .weather-pill[data-glass="minimal"] {
    background: var(--weather-glass-minimal-fill);
    backdrop-filter: none;
    box-shadow: inset 0 0 0 1px var(--weather-glass-rim);
  }

  .weather-pill[data-glass="frosted"] {
    background: var(--weather-glass-frosted-fill);
    backdrop-filter: blur(12px) saturate(130%);
    box-shadow:
      inset 0 0 0 1px var(--weather-glass-rim),
      0 1px 2px var(--weather-glass-depth);
  }

  .weather-temp {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .weather-label {
    white-space: nowrap;
  }

  .weather-pill[data-size="compact"] {
    gap: 4px;
    padding: 2px 9px;
    font-size: var(--text-label);
  }

  .weather-pill[data-size="compact"] .weather-label {
    display: none;
  }

  .weather-pill[data-size="large"] {
    gap: 8px;
    padding: 6px 16px;
    font-size: var(--text-reading);
  }

  .weather-pill[data-size="large"] .weather-glyph {
    font-size: var(--text-object-title);
  }

  .weather-city {
    color: var(--weather-glass-ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-inline-size: 0;
  }

  @media (prefers-reduced-transparency: reduce) {
    .weather-pill,
    .weather-pill[data-glass="frosted"],
    .weather-pill[data-glass="minimal"] {
      background: var(--weather-glass-solid-fill);
      backdrop-filter: none;
    }
  }

  /* Hidden by geometry (width/height 0), never display:none so Chromium
     keeps the SVG filter definition resolvable for backdrop-filter: url(). */
  .snell-defs {
    position: absolute;
    inline-size: 0;
    block-size: 0;
    overflow: hidden;
    pointer-events: none;
  }

  .weather-anchor {
    position: absolute;
    z-index: 20;
    inset-inline: 0;
  }

  .control {
    position: absolute;
    z-index: 1;
    transition-property: translate;
    transition-timing-function: var(--ease-emphasized);
    display: grid;
    place-items: center;
    border-radius: var(--radius-capsule);
    background: var(--disc-fill);
    box-shadow:
      inset 0 0 0 0.5px var(--disc-rim),
      inset 0 1px 0 var(--disc-rim);
    color: var(--sky-ink);
  }

  .stacked .control {
    --sky-ink: var(--color-text);
    --disc-fill: var(--color-fill);
    --disc-rim: var(--color-border);
  }

  .control :global(:is(.ntp-account, .sign-in, .icon-button)) {
    --color-text: var(--sky-ink);
    --color-muted: var(--sky-ink);
    --color-label-secondary: var(--sky-ink);
  }

  .note {
    position: absolute;
    inset-inline: 0;
    inset-block-end: 28px;
    margin: 0 auto;
    padding-inline: 24px;
    color: var(--color-faint);
    font-size: var(--text-label);
    line-height: 1.5;
    text-align: center;
  }

  .figures {
    position: absolute;
    inset-inline: 0;
    inset-block-end: 24px;
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 8px;
    padding-inline: 24px;
    transition:
      opacity var(--motion-base) var(--ease-out),
      translate var(--motion-base) var(--ease-out);
  }

  .mark,
  .greeting,
  .when {
    transition: opacity var(--motion-base) var(--ease-out);
  }

  .newtab:has(:global(.dock[data-open="true"])) :is(.mark, .greeting, .when) {
    opacity: 0;
  }

  .figure {
    display: flex;
    align-items: center;
    gap: 7px;
    block-size: 34px;
    padding: 0 14px 0 12px;
    border: 0;
    border-radius: var(--radius-capsule);
    background: color-mix(in srgb, var(--color-text) 5%, transparent);
    color: var(--color-muted);
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    white-space: nowrap;
    animation: arrive var(--motion-page) var(--ease-emphasized) 80ms backwards;
  }

  .figure :global(svg) {
    flex: none;
    color: var(--color-faint);
  }

  .value {
    color: var(--color-text);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .custom .control {
    --sky-ink: var(--color-text);
  }

  .custom .figure {
    background: var(--figure-surface, var(--color-surface));
    color: var(--color-label-secondary);
  }

  :global(:root:not([data-material="none"])[data-material]) .newtab.custom {
    --figure-surface: color-mix(in srgb, var(--color-surface) 92%, transparent);
  }

  @container newtab (inline-size < 720px) {
    .figure .name {
      position: absolute;
      inline-size: 1px;
      block-size: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
  }

  @container newtab (inline-size < 460px) {
    .weather-pill[data-size="large"] {
      padding: 4px 12px;
      font-size: var(--text-body);
    }

    .weather-pill .weather-label {
      display: none;
    }
  }

  @container newtab (inline-size < 300px) {
    .when {
      flex-direction: column;
      align-items: center;
      gap: 4px;
    }

    .date {
      font-size: var(--text-label);
    }

    .date::before {
      display: none;
    }

    .figures {
      padding-inline: 8px;
      gap: 4px;
    }

    .figure {
      gap: 4px;
      padding-inline: 8px;
    }
  }

  .arriving :is(.sky, .mark, .greeting, .when, .control) {
    transition: opacity 640ms var(--ease-out);
  }

  .arriving:not([data-ready="true"]) :is(.sky, .mark, .greeting, .when, .control) {
    opacity: 0;
  }

  .entering .page {
    animation: settle 320ms var(--ease-out) backwards;
  }

  .entering .mark {
    animation: rise 720ms var(--ease-emphasized) 40ms backwards;
  }

  .entering :is(.greeting, .when) {
    animation: rise-after 640ms var(--ease-emphasized) 120ms backwards;
  }

  @keyframes settle {
    from {
      opacity: 0;
    }
  }

  @keyframes rise {
    from {
      opacity: 0;
      filter: blur(8px);
      translate: 0 18px;
    }
  }

  @keyframes rise-after {
    from {
      opacity: 0;
      translate: 0 10px;
    }
  }

  @keyframes arrive {
    from {
      opacity: 0;
    }
  }

  @media (forced-colors: active) {
    .sky {
      display: none;
    }

    .custom .figure {
      background: Canvas;
      color: CanvasText;
    }

    .name {
      fill: CanvasText;
    }

    .greeting,
    .when,
    .weather-pill {
      color: CanvasText;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .figure,
    .entering :is(.page, .mark, .greeting, .when) {
      animation: none;
    }

    .arriving :is(.sky, .mark, .greeting, .when, .control),
    .figures {
      transition: none;
    }
  }

  :global(:root[data-reduce-motion="true"])
    :is(.figure, .entering .page, .entering .mark, .entering .greeting, .entering .when) {
    animation: none;
  }

  :global(:root[data-reduce-motion="true"])
    :is(.arriving .sky, .arriving .mark, .arriving .control, .figures) {
    transition: none;
  }

  /* Tier 1 Hero Floating Pills in global Liquid Glass mode. */
  :global(:root[data-surface="liquid-glass"]) .field {
    border-radius: var(--radius-panel);
    background: var(--glass-tint);
    backdrop-filter: var(--glass-backdrop);
    box-shadow: var(--glass-rim-shadow), var(--shadow-float);
  }

  :global(:root[data-surface="liquid-glass"]) .weather-pill {
    backdrop-filter: var(--glass-backdrop);
    box-shadow: var(--glass-rim-shadow), var(--shadow-float);
  }

  :global(:root[data-surface="liquid-glass"]) .figure {
    background: var(--weather-glass-fill);
    backdrop-filter: var(--glass-backdrop);
    box-shadow: var(--glass-rim-shadow), var(--shadow-float);
    color: var(--weather-glass-ink-muted);
    text-shadow: var(--weather-glass-text-shadow);
  }

  :global(:root[data-surface="liquid-glass"]) .figure :global(svg),
  :global(:root[data-surface="liquid-glass"]) .figure .value {
    color: var(--weather-glass-ink);
  }

  :global(:root[data-surface="liquid-glass"]) .control {
    background: var(--glass-sublens-bg);
    box-shadow: var(--glass-sublens-shadow);
  }

  @supports (backdrop-filter: url("#kaze-snell-rim")) {
    :global(:root[data-surface="liquid-glass"][data-glass-refraction="true"])
      :is(.field, .weather-pill, .figure)[data-snell="true"] {
      backdrop-filter: url("#kaze-snell-rim") var(--glass-backdrop);
    }
  }
</style>
