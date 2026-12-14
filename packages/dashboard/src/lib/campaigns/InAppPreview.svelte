<script lang="ts">
  import type { InAppPreviewProps } from '../types';
  let { title, presentation, button, body }: InAppPreviewProps = $props();
</script>

<div class="cm-preview-stage" class:notice={presentation === 'notification'}>
  <div class="cm-preview-card">
    {#if title}<strong>{title}</strong>{/if}
    {@render body()}
    {#if button || presentation === 'modal'}
      <div class="cm-buttons cm:justify-end">
        {#if button}<b>{button.label}</b>{/if}
        {#if presentation === 'modal'}<span>{button ? 'Close' : 'Got it'}</span>{/if}
      </div>
    {/if}
  </div>
</div>
