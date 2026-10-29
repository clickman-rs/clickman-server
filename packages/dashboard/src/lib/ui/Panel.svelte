<script lang="ts">
  import type { Snippet } from 'svelte';
  // A titled surface. Its content picks `cm-panel-body` for padding or `cm-flush` for a table.
  let {
    title,
    note,
    label,
    danger = false,
    class: className = '',
    actions,
    children,
  }: {
    title?: string;
    note?: string;
    label?: string;
    danger?: boolean;
    class?: string;
    actions?: Snippet;
    children?: Snippet;
  } = $props();
</script>

<section class="cm-surface {className}" class:cm-danger={danger} aria-label={label}>
  {#if title || actions}<header class="cm-panel-head">
      <div class="cm:min-w-0">
        {#if title}<h2>{title}</h2>{/if}
        {#if note}<p class="cm-note">{note}</p>{/if}
      </div>
      {#if actions}<div class="cm:flex cm:shrink-0 cm:items-center cm:gap-1">
          {@render actions()}
        </div>{/if}
    </header>{/if}
  {@render children?.()}
</section>
