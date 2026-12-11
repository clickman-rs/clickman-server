<script lang="ts">
  import { tick } from 'svelte';
  import Button from './Button.svelte';
  import type { Choice } from './choices';
  let {
    label,
    value,
    options,
    onchange,
    empty,
    createLabel,
    oncreate,
    disabled = false,
  }: {
    label: string;
    value: string;
    options: Choice[];
    onchange: (key: string) => void;
    empty?: string;
    createLabel?: string;
    oncreate?: () => void;
    disabled?: boolean;
  } = $props();
  const uid = $props.id();
  let opened = $state(false),
    term = $state(''),
    root: HTMLDivElement,
    toggle: HTMLButtonElement,
    search = $state<HTMLInputElement>();
  const choice = $derived(options.find((o) => o.key === value));
  const matches = $derived(
    options.filter((o) =>
      (o.name + ' ' + o.key + ' ' + (o.detail ?? ''))
        .toLowerCase()
        .includes(term.toLowerCase().trim()),
    ),
  );
  async function open() {
    opened = !opened;
    term = '';
    if (opened) {
      await tick();
      search?.focus();
    }
  }
  function choose(key: string) {
    onchange(key);
    opened = false;
    toggle.focus();
  }
</script>

<svelte:window
  onpointerdown={(e) => {
    if (opened && !root.contains(e.target as Node)) opened = false;
  }}
/>
<div
  class="cm-picker"
  bind:this={root}
  onfocusout={(e) => {
    if (e.relatedTarget && !root.contains(e.relatedTarget as Node)) opened = false;
  }}
>
  <span id={uid + '-name'}>{label}</span>
  <button
    bind:this={toggle}
    type="button"
    class="cm-picker-toggle"
    aria-labelledby={uid + '-name ' + uid + '-value'}
    aria-expanded={opened}
    {disabled}
    onclick={open}
  >
    <span id={uid + '-value'}>{choice?.name ?? (value || empty || 'Select…')}</span><span
      aria-hidden="true">⌄</span
    >
  </button>
  {#if opened}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions (Delegate keyboard navigation between the search and its option buttons.) -->
    <div
      class="cm-picker-pop"
      role="group"
      aria-label={label + ' options'}
      onkeydown={(e) => {
        if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          opened = false;
          toggle.focus();
        }
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          const nodes = Array.from(
            e.currentTarget.querySelectorAll<HTMLElement>('input,button:not(:disabled)'),
          );
          const n = nodes.indexOf(document.activeElement as HTMLElement);
          e.preventDefault();
          nodes[(n + (e.key === 'ArrowDown' ? 1 : -1) + nodes.length) % nodes.length]?.focus();
        }
      }}
    >
      <input
        bind:this={search}
        type="search"
        aria-label={'Search ' + label.toLowerCase()}
        placeholder="Search…"
        bind:value={term}
      />
      <div class="cm-picker-results">
        {#if empty && !term}<button type="button" class="cm-pick-option" onclick={() => choose('')}
            >{empty}</button
          >{/if}
        {#each matches as o (o.key)}
          <button
            type="button"
            class="cm-pick-option"
            class:chosen={o.key === value}
            onclick={() => choose(o.key)}
          >
            <span>{o.name}</span>{#if o.detail}<small>{o.detail}</small>{/if}
          </button>
        {:else}<p class="cm-note">No matches.</p>{/each}
      </div>
    </div>
  {/if}
  {#if oncreate}<div>
      <Button
        size="sm"
        variant="ghost"
        {disabled}
        onclick={() => {
          opened = false;
          oncreate?.();
        }}>+ {createLabel}</Button
      >
    </div>{/if}
</div>
