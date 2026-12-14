<script lang="ts">
  import { fields } from './template';
  import type { Settings } from './types';
  import CodeField from './CodeField.svelte';
  import Button from '../ui/Button.svelte';
  let {
    available,
    sample = $bindable(),
    insert,
    disabled,
    context,
    warning,
  }: {
    available: Settings;
    sample: string;
    insert: (text: string) => void;
    disabled: boolean;
    context: string;
    warning: string;
  } = $props();
  let filter = $state(''),
    status = $state('');
  const all = $derived(fields(available));
  const matches = $derived(
    all.filter((f) => (f.name + ' ' + f.description).toLowerCase().includes(filter.toLowerCase())),
  );
  const expression = (name: string) => '{{ ' + name + ' }}';
  async function copy(name: string) {
    try {
      await navigator.clipboard.writeText(expression(name));
      status = 'Copied ' + name;
    } catch {
      status = 'Could not copy. Select the variable to insert it.';
    }
  }
</script>

{#if warning}<p class="cm-note cm-warning">{warning}</p>{/if}
<details class="cm-disclosure">
  <summary>Liquid variables</summary>
  <p class="cm-note cm:mb-2">JSON5 sample data for preview and test sends only.</p>
  <CodeField language="json5" label="Preview variables" bind:value={sample} {disabled} />
</details>
<details class="cm-disclosure">
  <summary>Available variables <span class="cm-note"> · {all.length}</span></summary>
  <p class="cm-note cm:mb-2">
    {context} · Click a variable to insert it into the last edited field.
  </p>
  <input
    type="search"
    aria-label="Search variables"
    placeholder="Search variables"
    bind:value={filter}
    {disabled}
  />
  <div class="cm-variable-list">
    {#each matches as field (field.name)}
      <div class="cm-template-row">
        <button
          type="button"
          class="cm-variable"
          {disabled}
          onclick={() => insert(expression(field.name))}
        >
          <code>{expression(field.name)}</code>
          <span class="cm-note">{field.description} · {field.example}</span>
        </button>
        <Button
          size="sm"
          variant="ghost"
          aria-label={'Copy ' + field.name}
          onclick={() => copy(field.name)}>Copy</Button
        >
      </div>
    {:else}<p class="cm-note">No matching variables</p>{/each}
  </div>
  {#if status}<p class="cm-note" role="status">{status}</p>{/if}
</details>
