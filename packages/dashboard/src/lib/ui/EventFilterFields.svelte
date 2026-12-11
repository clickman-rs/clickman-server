<script lang="ts">
  import { Button } from './index';
  import { getEventChoices } from '../events/options';
  const readOptions = getEventChoices();
  const uid = $props.id();
  import type { FilterDraft } from './forms';
  let {
    filter = $bindable(),
    eventLabel = 'Event',
    filtersLabel = 'Property filters (JSON, optional)',
  }: { filter: FilterDraft; eventLabel?: string; filtersLabel?: string } = $props();
</script>

<datalist id={uid}
  >{#each readOptions().filter((o) => o.key.startsWith('event:')) as o}<option value={o.name}
    ></option>{/each}</datalist
>
<div class="cm:grid cm:items-start cm:gap-3 cm:sm:grid-cols-2">
  <div class="cm:grid cm:gap-2">
    {#each filter.events as _, index}
      <div class="cm:flex cm:items-end cm:gap-2">
        <label class="cm:flex-1">
          {index === 0 ? eventLabel : `${eventLabel} alternative ${index + 1}`}
          <input
            list={uid}
            bind:value={filter.events[index]}
            required
            maxlength="200"
            placeholder="checkout_started"
          />
        </label>
        {#if filter.events.length > 1}
          <Button
            variant="ghost"
            onclick={() => (filter.events = filter.events.filter((_, i) => i !== index))}
            aria-label={`Remove ${eventLabel.toLowerCase()} ${index + 1}`}>Remove</Button
          >
        {/if}
      </div>
    {/each}
    <div>
      <Button
        variant="ghost"
        size="sm"
        class="cm:-ml-2.5"
        onclick={() => (filter.events = [...filter.events, ''])}>+ Alternative event</Button
      >
    </div>
  </div>
  <label>{filtersLabel}<input bind:value={filter.where} placeholder={'{"plan":"paid"}'} /></label>
</div>
