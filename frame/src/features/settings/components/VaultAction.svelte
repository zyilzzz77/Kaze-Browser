<script lang="ts">
  import type { IconSvgElement } from "@hugeicons/svelte";
  import { Tick02Icon } from "@hugeicons/core-free-icons";
  import * as m from "$shared/i18n/messages";
  import Icon from "$shared/ui/Icon";

  /** A quiet glyph at the end of a vault row. Every one is the same square, so
   *  the columns they form hold whatever the row says or does. */
  let {
    icon,
    label,
    onclick,
    pressed,
    done = false,
    danger = false,
    disabled = false,
  }: {
    icon: IconSvgElement;
    label: string;
    onclick: () => void;
    /** For one that stays on, such as a password being shown. */
    pressed?: boolean;
    /** Just copied: a tick stands in for the glyph. */
    done?: boolean;
    danger?: boolean;
    disabled?: boolean;
  } = $props();
</script>

<button
  type="button"
  class="vault-action"
  aria-label={label}
  title={done ? m.vault_copied() : label}
  aria-pressed={pressed}
  data-done={done || undefined}
  data-danger={danger || undefined}
  {disabled}
  {onclick}
>
  <Icon icon={done ? Tick02Icon : icon} size={15} />
</button>

<style>
  /* The row under the pointer, or being worked in, is the one to read. */
  :global(.vault-row):is(:hover, :focus-within) {
    --vault-action-rest: var(--color-muted);
  }

  .vault-action {
    display: grid;
    flex: none;
    place-items: center;
    box-sizing: border-box;
    width: 26px;
    height: 26px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-inset);
    background: transparent;
    color: var(--vault-action-rest, var(--color-faint));
    cursor: default;
    transition:
      color var(--motion-instant) var(--ease-smooth),
      background-color var(--motion-instant) var(--ease-smooth);
  }

  .vault-action[aria-pressed="true"],
  .vault-action[data-done] {
    color: var(--color-text);
  }

  .vault-action:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -2px;
  }

  .vault-action:disabled {
    opacity: 0.4;
  }

  .vault-action:hover:not(:disabled) {
    background: var(--color-fill-hover);
    color: var(--color-text);
  }

  .vault-action[data-danger]:is(:hover, :focus-visible):not(:disabled) {
    background: color-mix(in srgb, var(--color-danger) 14%, transparent);
    color: var(--color-danger);
  }
</style>
