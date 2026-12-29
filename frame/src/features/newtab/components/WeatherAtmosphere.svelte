<script lang="ts">
  import { onMount } from "svelte";
  import type { WeatherAtmosphere } from "$shared/ipc/bindings";
  import { reducedMotion } from "$shared/lib/motion";

  let {
    atmosphere = "cloudy",
    isDay = false,
  }: {
    atmosphere?: WeatherAtmosphere;
    isDay?: boolean;
  } = $props();

  let visible = $state(typeof document === "undefined" || document.visibilityState === "visible");
  let focused = $state(typeof document === "undefined" || document.hasFocus());
  let reduced = $state(reducedMotion());

  onMount(() => {
    const onVis = () => (visible = document.visibilityState === "visible");
    const onFocus = () => (focused = true);
    const onBlur = () => (focused = false);
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    const onMotion = () => (reduced = reducedMotion());
    document.addEventListener("visibilitychange", onVis);
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);
    mq.addEventListener("change", onMotion);
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
      mq.removeEventListener("change", onMotion);
    };
  });

  let paused = $derived(!visible || !focused || reduced);
</script>

<div
  class="atmosphere"
  class:paused
  data-atmosphere={atmosphere}
  data-day={isDay ? "true" : "false"}
  aria-hidden="true"
>
  {#if atmosphere === "cloudy" || atmosphere === "partly_cloudy" || atmosphere === "fog"}
    <div class="cloud cloud-a"></div>
    <div class="cloud cloud-b"></div>
  {/if}
  {#if atmosphere === "rain" || atmosphere === "drizzle" || atmosphere === "thunderstorm"}
    <div class="rain-layer"></div>
  {/if}
  {#if atmosphere === "snow"}
    <div class="snow-layer"></div>
  {/if}
  {#if atmosphere === "clear" && !isDay}
    <div class="stars-layer"></div>
  {/if}
</div>

<style>
  .atmosphere {
    position: absolute;
    inset: 0;
    overflow: hidden;
    pointer-events: none;
  }

  .cloud {
    position: absolute;
    inset-block-start: 6%;
    inline-size: 64%;
    block-size: 38%;
    border-radius: var(--radius-capsule);
    background: radial-gradient(ellipse at center, var(--sky-day-disc-fill) 0%, transparent 72%);
    opacity: 0.42;
    will-change: transform;
    animation: drift 42s var(--ease-in-out) infinite alternate;
  }

  .cloud-b {
    inset-block-start: 18%;
    inset-inline-start: 42%;
    opacity: 0.3;
    animation-duration: 58s;
    animation-direction: alternate-reverse;
  }

  [data-atmosphere="fog"] .cloud {
    inset-block-start: 28%;
    inline-size: 90%;
    block-size: 52%;
    opacity: 0.5;
  }

  .rain-layer {
    position: absolute;
    inset: -24% 0 0;
    background-image: repeating-linear-gradient(
      102deg,
      transparent 0 28px,
      var(--sky-day-disc-rim) 28px 29px,
      transparent 29px 64px
    );
    opacity: 0.22;
    will-change: transform;
    animation: rainfall 1.4s linear infinite;
  }

  [data-atmosphere="drizzle"] .rain-layer {
    opacity: 0.14;
    animation-duration: 2.2s;
  }

  .snow-layer {
    position: absolute;
    inset: -20% 0 0;
    background-image: radial-gradient(circle, var(--sky-day-ink) 1px, transparent 2px);
    background-size: 56px 56px;
    opacity: 0.28;
    will-change: transform;
    animation: snowfall 9s linear infinite;
  }

  .stars-layer {
    position: absolute;
    inset: 0;
    background-image: radial-gradient(circle, var(--sky-night-name) 1px, transparent 1.5px);
    background-size: 88px 72px;
    opacity: 0.24;
    animation: twinkle 6s var(--ease-in-out) infinite alternate;
  }

  .paused .cloud,
  .paused .rain-layer,
  .paused .snow-layer,
  .paused .stars-layer {
    animation-play-state: paused;
  }

  @keyframes drift {
    from {
      transform: translate3d(-6%, 0, 0);
    }

    to {
      transform: translate3d(10%, 2%, 0);
    }
  }

  @keyframes rainfall {
    from {
      transform: translate3d(0, 0, 0);
    }

    to {
      transform: translate3d(-14px, 16%, 0);
    }
  }

  @keyframes snowfall {
    from {
      transform: translate3d(0, 0, 0);
    }

    to {
      transform: translate3d(12px, 16%, 0);
    }
  }

  @keyframes twinkle {
    from {
      opacity: 0.16;
    }

    to {
      opacity: 0.34;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .cloud,
    .rain-layer,
    .snow-layer,
    .stars-layer {
      animation: none;
    }
  }
</style>
