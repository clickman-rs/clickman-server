<script lang="ts">
  import { untrack } from 'svelte';
  import ResourcePicker from '../ui/ResourcePicker.svelte';
  import type { Choice } from '../ui/choices';
  let {
    value,
    allowEnrollment = false,
    disabled = false,
    events,
    segments,
    onchange,
    oncreate,
  }: {
    value: string;
    allowEnrollment?: boolean;
    disabled?: boolean;
    events: Choice[];
    segments: Choice[];
    onchange: (value: string) => void;
    oncreate: () => void;
  } = $props();
  const kind = (v: string) =>
    v === 'entry' ? 'entry' : v.startsWith('segment:') ? 'segment' : 'event';
  let mode = $state(untrack(() => kind(value)));
  // A segment created in the child dialog updates the field while it is mounted.
  $effect(() => {
    if (value) mode = kind(value);
  });
</script>

<label
  >Trigger type<select
    {disabled}
    value={mode}
    onchange={(e) => {
      mode = e.currentTarget.value;
      onchange(mode === 'entry' ? 'entry' : '');
    }}
  >
    {#if allowEnrollment}<option value="entry">On campaign enrollment</option>{/if}
    <option value="event">Event occurs</option><option value="segment">Enters a segment</option>
  </select></label
>
{#if mode === 'event'}<ResourcePicker
    label="Event"
    {value}
    options={events}
    {disabled}
    {onchange}
  />
{:else if mode === 'segment'}<ResourcePicker
    label="Segment"
    {value}
    options={segments}
    {disabled}
    {onchange}
    createLabel="Create segment"
    {oncreate}
  />{/if}
