<script lang="ts">
  import "$styles/tokens/hero-glass.css";
  import { onDestroy } from "svelte";
  import { commands, type WeatherLocation, type WeatherSnapshot } from "$shared/ipc/bindings";
  import { preferences } from "$domain/preferences";
  import { airspaceCut } from "$session/airspace.svelte";
  import * as m from "$shared/i18n/messages";
  import {
    formatTemp,
    serializeLocation,
    weatherGlyph,
    weatherLabel,
    type TempUnit,
  } from "../lib/weather";

  let {
    snapshot,
    location,
    unit,
    loading,
    error,
    closing = false,
    onrefresh,
    onselectlocation,
    onclose,
  }: {
    snapshot: WeatherSnapshot | null;
    location: WeatherLocation | null;
    unit: TempUnit;
    loading: boolean;
    error: string;
    closing?: boolean;
    onrefresh: () => void;
    onselectlocation: (loc: WeatherLocation) => void;
    onclose: () => void;
  } = $props();

  let search = $state("");
  let results = $state<WeatherLocation[]>([]);
  let searching = $state(false);
  let detecting = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  onDestroy(() => clearTimeout(timer));

  function handleSearchInput(value: string) {
    search = value;
    clearTimeout(timer);
    const trimmed = value.trim();
    if (trimmed.length < 2) {
      results = [];
      searching = false;
      return;
    }
    searching = true;
    timer = setTimeout(async () => {
      try {
        const lang = (preferences.value("ui.language") || "en").slice(0, 2);
        const found = await commands.weatherSearchCities(trimmed, lang === "sy" ? "en" : lang);
        results = found ?? [];
      } catch {
        results = [];
      } finally {
        searching = false;
      }
    }, 280);
  }

  async function pickCity(city: WeatherLocation) {
    results = [];
    search = "";
    await preferences.set("ui.newtab-weather-auto", "false");
    await preferences.set("ui.newtab-weather-location", serializeLocation(city));
    onselectlocation(city);
  }

  async function detectAreaOptIn() {
    if (detecting) return;
    detecting = true;
    try {
      const detected = await commands.weatherDetectCityOptIn();
      if (detected) {
        await preferences.set("ui.newtab-weather-auto", "true");
        await preferences.set("ui.newtab-weather-location", serializeLocation(detected));
        onselectlocation(detected);
      }
    } finally {
      detecting = false;
    }
  }

  function toggleUnit(next: TempUnit) {
    void preferences.set("ui.newtab-weather-unit", next);
  }
</script>

<div
  class="weather-popover"
  data-hero-glass="true"
  data-closing={closing || undefined}
  role="dialog"
  aria-label={m.ntp_weather_title()}
  use:airspaceCut={{ key: "newtab-weather", active: true, radius: 22 }}
>
  <header class="head">
    <div class="title-block">
      {#if snapshot}
        <span class="temp-row">
          <span class="glyph" aria-hidden="true">
            {weatherGlyph(snapshot.atmosphere, snapshot.isDay)}
          </span>
          <span class="temp">{formatTemp(snapshot.temperatureC, unit)}</span>
        </span>
        <span class="subtitle">
          {weatherLabel(snapshot)} · {snapshot.location.name}
        </span>
      {:else if location}
        <span class="subtitle">{location.name}</span>
      {:else}
        <span class="subtitle">{m.ntp_weather_choose_city()}</span>
      {/if}
    </div>
    <div class="head-actions">
      <div class="unit-toggle" role="group" aria-label={m.ntp_weather_unit()}>
        <button
          type="button"
          class="unit-btn"
          class:active={unit === "c"}
          onclick={() => toggleUnit("c")}
        >
          °C
        </button>
        <button
          type="button"
          class="unit-btn"
          class:active={unit === "f"}
          onclick={() => toggleUnit("f")}
        >
          °F
        </button>
      </div>
      <button type="button" class="action-btn" disabled={loading} onclick={onrefresh}>
        {loading ? "…" : m.ntp_weather_refresh()}
      </button>
      <button type="button" class="action-btn" onclick={onclose} aria-label={m.ntp_close()}>
        ×
      </button>
    </div>
  </header>

  {#if snapshot}
    <dl class="metrics">
      <div class="metric">
        <dt>{m.ntp_weather_feels_like()}</dt>
        <dd>{formatTemp(snapshot.apparentTemperatureC, unit)}</dd>
      </div>
      <div class="metric">
        <dt>{m.ntp_weather_humidity()}</dt>
        <dd>{snapshot.humidityPct}%</dd>
      </div>
      <div class="metric">
        <dt>{m.ntp_weather_wind()}</dt>
        <dd>{Math.round(snapshot.windSpeedKmh ?? 0)} km/h</dd>
      </div>
      <div class="metric">
        <dt>{m.ntp_weather_clouds()}</dt>
        <dd>{snapshot.cloudCoverPct}%</dd>
      </div>
    </dl>
  {/if}

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}

  <div class="city-picker">
    <input
      type="search"
      class="city-input"
      value={search}
      placeholder={m.ntp_weather_search_placeholder()}
      aria-label={m.ntp_weather_search_placeholder()}
      oninput={(e) => handleSearchInput((e.currentTarget as HTMLInputElement).value)}
    />
    <button
      type="button"
      class="detect-btn"
      disabled={detecting}
      onclick={() => void detectAreaOptIn()}
    >
      {detecting ? "…" : m.ntp_weather_detect_area()}
    </button>
  </div>

  {#if searching}
    <p class="hint">{m.ntp_weather_searching()}</p>
  {:else if results.length > 0}
    <ul class="city-list">
      {#each results as city (`${city.name}-${city.latitude}-${city.longitude}`)}
        <li>
          <button type="button" class="city-row" onclick={() => void pickCity(city)}>
            <span class="city-name">{city.name}</span>
            <span class="city-meta">
              {[city.admin1, city.country].filter(Boolean).join(", ")}
            </span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  <footer class="foot">
    <span>{snapshot?.attribution ?? "Open-Meteo (CC-BY-4.0)"}</span>
  </footer>
</div>

<style>
  .weather-popover {
    position: absolute;
    z-index: 20;
    inset-inline: 0;
    margin-inline: auto;
    inline-size: min(360px, calc(100% - 32px));
    padding: 14px;
    border: 0;
    border-radius: var(--radius-panel);
    background: var(--hero-glass-sheet-bg);
    backdrop-filter: var(--hero-glass-sheet-backdrop);
    box-shadow: var(--shadow-popover), var(--hero-glass-rim-shadow);
    color: var(--hero-glass-ink);
    text-shadow: var(--hero-glass-text-shadow);
    display: flex;
    flex-direction: column;
    gap: 12px;
    transform-origin: top center;
    animation: weather-pop-in var(--motion-base) var(--ease-emphasized);
  }

  .weather-popover[data-closing="true"] {
    pointer-events: none;
    animation: weather-pop-out var(--motion-fast) var(--ease-exit) forwards;
  }

  .weather-popover[data-closing="true"] > :global(*) {
    opacity: 0;
    transition: opacity var(--motion-fast) var(--ease-exit);
  }

  @keyframes weather-pop-in {
    from {
      scale: 0.96;
      translate: 0 -6px;
    }
  }

  @keyframes weather-pop-out {
    to {
      scale: 0.96;
      translate: 0 -4px;
    }
  }

  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
  }

  .title-block {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-inline-size: 0;
  }

  .temp-row {
    display: flex;
    align-items: baseline;
    gap: 6px;
  }

  .glyph {
    font-size: var(--text-title);
    filter: var(--hero-glass-icon-shadow);
  }

  .temp {
    font-size: var(--text-title);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .subtitle {
    color: var(--hero-glass-ink-muted);
    font-size: var(--text-label);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .head-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }

  .unit-toggle {
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-control-compact);
    background: var(--hero-glass-subcard-bg);
  }

  .unit-btn,
  .action-btn,
  .detect-btn {
    block-size: var(--control-height);
    padding-inline: 8px;
    border: 0;
    border-radius: var(--radius-control-compact);
    background: var(--hero-glass-subcard-bg);
    color: var(--hero-glass-ink);
    font: inherit;
    font-size: var(--text-caption);
    font-weight: 500;
    cursor: default;
    transition:
      background-color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  :is(.unit-btn, .action-btn, .detect-btn):active:not(:disabled) {
    scale: 0.96;
    transition-duration: var(--motion-instant);
  }

  .unit-btn {
    background: transparent;
    color: var(--hero-glass-ink-muted);
  }

  .unit-btn.active {
    background: var(--color-lit);
    color: var(--color-on-lit);
    text-shadow: none;
  }

  .detect-btn {
    block-size: var(--control-regular);
    white-space: nowrap;
  }

  .action-btn:hover,
  .detect-btn:hover {
    background: var(--hero-glass-subcard-hover);
  }

  .metrics {
    margin: 0;
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .metric {
    padding: 8px 10px;
    border-radius: var(--radius-row);
    background: var(--hero-glass-subcard-bg);
    box-shadow: var(--hero-glass-row-active-rim);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .metric dt {
    color: var(--hero-glass-ink-faint);
    font-size: var(--text-caption);
  }

  .metric dd {
    margin: 0;
    font-size: var(--text-body);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .city-picker {
    display: flex;
    gap: 6px;
  }

  .city-input {
    flex: 1;
    min-inline-size: 0;
    block-size: var(--control-regular);
    padding-inline: 10px;
    border: 1px solid var(--hero-glass-divider);
    border-radius: var(--radius-control-compact);
    background: var(--hero-glass-subcard-bg);
    color: var(--hero-glass-ink);
    font: inherit;
    font-size: var(--text-label);
  }

  .city-input::placeholder {
    color: var(--hero-glass-ink-faint);
  }

  .city-input:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: 1px;
  }

  .city-list {
    margin: 0;
    padding: 0;
    list-style: none;
    max-block-size: 150px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .city-row {
    inline-size: 100%;
    padding: 6px 10px;
    border: 0;
    border-radius: var(--radius-row);
    background: transparent;
    color: var(--hero-glass-ink);
    font: inherit;
    text-align: start;
    display: flex;
    justify-content: space-between;
    gap: 8px;
    cursor: default;
  }

  .city-row:hover {
    background: var(--hero-glass-row-active);
  }

  .city-name {
    font-size: var(--text-label);
    font-weight: 500;
  }

  .city-meta {
    color: var(--hero-glass-ink-faint);
    font-size: var(--text-caption);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .hint,
  .error {
    margin: 0;
    font-size: var(--text-caption);
  }

  .hint {
    color: var(--hero-glass-ink-muted);
  }

  .error {
    color: var(--color-danger);
  }

  .foot {
    color: var(--hero-glass-ink-faint);
    font-size: var(--text-caption);
    display: flex;
    justify-content: space-between;
  }

  @media (forced-colors: active) {
    .weather-popover {
      border: 1px solid CanvasText;
      background: Canvas;
      color: CanvasText;
    }
  }
</style>
