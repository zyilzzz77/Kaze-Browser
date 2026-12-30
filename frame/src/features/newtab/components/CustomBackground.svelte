<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { reducedMotion } from "$shared/lib/motion";
  import {
    profileMediaUrl,
    shouldPauseGif,
    startpageAddonUrl,
    startpageBgUrl,
  } from "../lib/weather";

  let {
    profile = "",
    digest = "",
    bgId = "",
    addonPackId = "",
    addonAssetFile = "",
    previewSrc = "",
    isGif = false,
    width,
    height,
    dim = false,
    dimPct = 28,
    blurPx = 0,
    vignettePct = 25,
    onfailure,
  }: {
    profile?: string;
    digest?: string;
    bgId?: string;
    addonPackId?: string;
    addonAssetFile?: string;
    previewSrc?: string;
    isGif?: boolean;
    width: number;
    height: number;
    dim?: boolean;
    dimPct?: number;
    blurPx?: number;
    vignettePct?: number;
    onfailure: () => void;
  } = $props();

  let visible = $state(typeof document === "undefined" || document.visibilityState === "visible");
  let focused = $state(typeof document === "undefined" || document.hasFocus());
  let motionReduced = $state(reducedMotion());

  onMount(() => {
    if (!isGif) return;
    const onVisibility = () => {
      visible = document.visibilityState === "visible";
    };
    const onFocus = () => {
      focused = true;
    };
    const onBlur = () => {
      focused = false;
    };
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    const onMotion = () => {
      motionReduced = reducedMotion();
    };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);
    media.addEventListener("change", onMotion);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
      media.removeEventListener("change", onMotion);
    };
  });

  // Pause animated GIFs on tab hide, window blur/minimize, or reduced motion by swapping
  // to the pre-extracted Rust frame-0 static poster (?still=1) for 0% idle CPU/GPU.
  let pauseGif = $derived(
    isGif && shouldPauseGif(visible ? "visible" : "hidden", focused, motionReduced),
  );

  let src = $derived.by(() => {
    if (previewSrc) {
      return previewSrc;
    }
    if (addonPackId && addonAssetFile) {
      return startpageAddonUrl(addonPackId, addonAssetFile, pauseGif);
    }
    if (bgId) {
      return startpageBgUrl(bgId, pauseGif);
    }
    if (profile && digest) {
      const px = untrack(() =>
        Math.min(2560, Math.max(1, Math.ceil(Math.max(width, height) * window.devicePixelRatio))),
      );
      return profileMediaUrl(profile, digest, px);
    }
    return null;
  });

  let effectiveDim = $derived(
    previewSrc || bgId || addonPackId ? Math.max(0, Math.min(85, dimPct)) : dim ? 35 : 0,
  );
  let effectiveBlur = $derived(Math.max(0, Math.min(24, blurPx)));
  let effectiveVignette = $derived(
    previewSrc || bgId || addonPackId ? Math.max(0, Math.min(80, vignettePct)) : 0,
  );
</script>

{#if src}
  <img
    {src}
    alt=""
    decoding="async"
    data-gif-paused={isGif ? String(pauseGif) : undefined}
    style:filter={effectiveBlur > 0 ? `blur(${effectiveBlur}px)` : undefined}
    style:scale={effectiveBlur > 0 ? "1.04" : undefined}
    onerror={onfailure}
  />
  {#if effectiveDim > 0}
    <div class="dim" style:opacity={effectiveDim / 100}></div>
  {/if}
  {#if effectiveVignette > 0}
    <div class="vignette" style:opacity={effectiveVignette / 100}></div>
  {/if}
{/if}

<style>
  img,
  .dim,
  .vignette {
    position: absolute;
    inset: 0;
    inline-size: 100%;
    block-size: 100%;
    pointer-events: none;
  }

  img {
    object-fit: cover;
    object-position: center;
  }

  .dim {
    background: var(--color-canvas);
  }

  .vignette {
    background: radial-gradient(ellipse at center, transparent 42%, var(--color-canvas) 100%);
  }
</style>
