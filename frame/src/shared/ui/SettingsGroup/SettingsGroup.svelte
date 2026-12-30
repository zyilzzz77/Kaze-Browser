<script lang="ts">
  import type { Snippet } from "svelte";
  let {
    title,
    description,
    count,
    actions,
    children,
  }: {
    title: string;
    description?: string;
    /** How many the card lists, beside its title. */
    count?: string;
    /** What can be done to the list as a whole, at the end of the heading. */
    actions?: Snippet;
    children: Snippet;
  } = $props();
  const uid = $props.id();
</script>

<section class="ui-settings-section" aria-labelledby={uid}>
  {#if count !== undefined || actions}
    <header>
      <h2 id={uid}>{title}</h2>
      {#if count !== undefined}<span class="count">{count}</span>{/if}
      {#if actions}<div class="actions">{@render actions()}</div>{/if}
    </header>
  {:else}<h2 id={uid}>{title}</h2>{/if}
  <div class="ui-settings-group">{@render children()}</div>
  {#if description}<p class="ui-settings-note">{description}</p>{/if}
</section>

<style>
  /* A grouped card; rows share one surface and are divided by inset
     hairlines drawn by the rows themselves. */
  .ui-settings-section {
    margin-block: 0 34px;
  }

  /* The heading is the page's skeleton, so it carries the page's voice: a
     small grey caption over a card leaves the page with no structure to
     read at a glance. It aligns to the row label rather than the card edge,
     which is what makes a group look set into the page instead of on it. */
  h2 {
    margin: 0 0 10px;
    padding-inline: 16px;
    color: var(--color-text);
    font-size: 15px;
    font-weight: 600;
    line-height: 20px;
    letter-spacing: -0.012em;
  }

  /* As tall as a control, so a list with actions and one with only a count
     stand the same distance from their headings. */
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: var(--control-height);
    margin: 0 0 10px;
  }

  header h2 {
    margin: 0;
    padding-inline-end: 0;
  }

  .count {
    color: var(--color-faint);
    font-size: var(--text-body);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .actions {
    display: flex;
    flex: none;
    align-items: center;
    gap: 6px;
    margin-inline-start: auto;
  }

  /* No outline: the card now steps a real distance off the page, and a
     hairline on top of a luminance step reads as weight rather than edge. */
  .ui-settings-group {
    overflow: hidden;
    border-radius: var(--radius-card);
    background: var(--color-surface);
    box-shadow: var(--shadow-card);
  }

  /* Tier 3 nested card in Liquid Glass: translucent fill + -135deg specular
     rim, zero nested backdrop-filter blur. */
  :global(:root[data-surface="liquid-glass"]) .ui-settings-group {
    background: var(--glass-card-bg);
    box-shadow: var(--glass-rim-shadow);
  }

  .ui-settings-note {
    margin: 8px 16px 0;
    font-size: var(--text-label);
    line-height: 1.5;
    color: var(--color-muted);
  }

  @media (forced-colors: active) {
    .ui-settings-group {
      border: 1px solid ButtonText;
      box-shadow: none;
    }
  }
</style>
