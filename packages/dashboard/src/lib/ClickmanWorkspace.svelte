<script lang="ts">
  import { setContext } from 'svelte';
  import { previewKey } from './campaigns/template';
  import type { ClickmanWorkspaceProps } from './types';
  import Provider from './graphql/Provider.svelte';
  import WorkspaceContent from './WorkspaceContent.svelte';

  let {
    inAppPreview,
    client,
    route,
    onnavigate,
    createWebhook,
    createDestination,
    allowAccessKeys,
    maxRetentionDays,
  }: ClickmanWorkspaceProps = $props();
  setContext(previewKey, () => inAppPreview);
</script>

<div class="clickman">
  {#key client}
    <Provider {client}
      ><WorkspaceContent
        {route}
        {onnavigate}
        {createWebhook}
        {createDestination}
        {allowAccessKeys}
        {maxRetentionDays}
      /></Provider
    >
  {/key}
</div>
