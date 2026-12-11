<script lang="ts">
  import type { Schema, Settings, Value } from './types';
  let {
    schema,
    values,
    onchange,
  }: { schema: Schema; values: Settings; onchange: (values: Settings) => void } = $props();
  function update(key: string, value: Value | undefined) {
    const next = { ...values };
    if (value === undefined) delete next[key];
    else next[key] = value;
    onchange(next);
  }
</script>

{#each Object.entries(schema.properties ?? {}) as [key, field] (key)}
  <label class="cm-field"
    >{field.title ?? key}
    {#if field.enum}
      <select
        value={JSON.stringify(values[key])}
        onchange={(e) =>
          update(key, e.currentTarget.value ? JSON.parse(e.currentTarget.value) : undefined)}
      >
        <option value="">Choose…</option>{#each field.enum as v}<option value={JSON.stringify(v)}
            >{String(v)}</option
          >{/each}
      </select>
    {:else if field.type === 'integer' || field.type === 'number'}
      <input
        type="number"
        step={field.type === 'integer' ? 1 : 'any'}
        min={field.minimum}
        max={field.maximum}
        required={schema.required?.includes(key)}
        value={values[key] as number}
        oninput={(e) =>
          update(key, e.currentTarget.value === '' ? undefined : e.currentTarget.valueAsNumber)}
      />
    {:else if field.type === 'boolean'}
      <input
        type="checkbox"
        checked={values[key] === true}
        onchange={(e) => update(key, e.currentTarget.checked)}
      />
    {:else if field.type === 'object' || field.type === 'array'}
      <textarea
        value={JSON.stringify(values[key] ?? field.default ?? (field.type === 'object' ? {} : []))}
        onchange={(e) => {
          try {
            update(key, JSON.parse(e.currentTarget.value));
            e.currentTarget.setCustomValidity('');
          } catch {
            e.currentTarget.setCustomValidity('Enter valid JSON');
            e.currentTarget.reportValidity();
          }
        }}></textarea>
    {:else}
      <input
        required={schema.required?.includes(key)}
        value={String(values[key] ?? '')}
        oninput={(e) => update(key, e.currentTarget.value || undefined)}
      />
    {/if}
  </label>
{/each}
