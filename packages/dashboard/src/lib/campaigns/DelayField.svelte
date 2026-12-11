<script lang="ts">
  import { untrack } from 'svelte';
  import { unitFor, timeUnits } from './workflow';
  let { value, onchange }: { value: number; onchange: (seconds: number) => void } = $props();
  let unit = $state(untrack(() => unitFor(value).seconds));
</script>

<div class="cm-delay">
  <label
    >Delay after trigger<input
      type="number"
      min="0"
      max={31536000 / unit}
      step="1"
      value={value / unit}
      oninput={(e) => onchange(e.currentTarget.valueAsNumber * unit)}
    /></label
  >
  <label
    >Unit<select
      value={unit}
      onchange={(e) => {
        const count = value / unit;
        unit = Number(e.currentTarget.value);
        onchange(count * unit);
      }}
    >
      {#each timeUnits as u}<option value={u.seconds}>{u.label}</option>{/each}
    </select></label
  >
</div>
