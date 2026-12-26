<script lang="ts">
  import * as m from "$shared/i18n/messages";
  import { targets } from "../lib/words";

  /** The system's own list: it opens above the page, past the panel's cut. */
  let { value, onchange }: { value: string; onchange: (tag: string) => void } = $props();
  const options = targets();
</script>

<select
  class="target"
  aria-label={m.translate_target()}
  {value}
  onchange={(event) => onchange(event.currentTarget.value)}
>
  {#each options as { tag, name } (tag)}<option value={tag}>{name}</option>{/each}
</select>

<style>
  .target {
    width: 100%;
    min-width: 0;
    height: var(--field-height);
    padding-inline: var(--control-inset);
    border: 0;
    border-radius: var(--radius-field);
    background: var(--color-field);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-label);
    outline: none;
    cursor: default;
  }

  .target:focus-visible {
    background: var(--color-field-hover);
    box-shadow: var(--shadow-field-focus);
  }
</style>
