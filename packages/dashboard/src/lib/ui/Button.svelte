<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';
  let {
    children,
    variant = 'primary',
    size = 'md',
    class: className = '',
    ...rest
  }: HTMLButtonAttributes & {
    children?: Snippet;
    variant?: 'primary' | 'toggle' | 'secondary' | 'ghost' | 'danger' | 'danger-ghost';
    size?: 'sm' | 'md';
  } = $props();
  const variants = {
    primary: 'cm:bg-brand cm:text-white cm:hover:bg-brand/90',
    toggle:
      'cm:text-muted cm:hover:text-ink cm:aria-pressed:bg-white cm:aria-pressed:text-ink cm:aria-pressed:shadow-sm',
    secondary: 'cm:border cm:border-line cm:bg-white cm:text-ink cm:shadow-xs cm:hover:bg-canvas',
    ghost: 'cm:text-muted cm:hover:bg-brand-light cm:hover:text-brand',
    danger: 'cm:border cm:border-red-200 cm:bg-white cm:text-red-700 cm:hover:bg-red-50',
    // A destructive action in a row of quiet ones.
    'danger-ghost': 'cm:text-red-700 cm:hover:bg-red-50',
  };
  const sizes = { sm: 'cm:h-8 cm:px-2.5', md: 'cm:h-9 cm:px-3.5' };
</script>

<button
  type="button"
  class="cm:inline-flex cm:shrink-0 cm:items-center cm:justify-center cm:gap-1.5 cm:rounded-lg cm:text-sm cm:font-medium cm:whitespace-nowrap cm:transition-colors cm:disabled:opacity-50 {variants[
    variant
  ]} {sizes[size]} {className}"
  {...rest}
>
  {#if children}{@render children()}{/if}
</button>
