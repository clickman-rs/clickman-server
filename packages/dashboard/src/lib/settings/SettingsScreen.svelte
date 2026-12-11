<script lang="ts">
  import { createQuery } from 'cachebay/svelte';
  import {
    ProjectAdminDocument,
    type ProjectAdminQuery,
    type ProjectAdminQueryVariables,
  } from '../graphql/generated';
  import { errorMessage } from '../graphql/errors';
  import type { Settings } from '../reports';
  import type { DestinationCreator } from '../types';
  import Button from '../ui/Button.svelte';
  import Email from './Email.svelte';
  const groups = ['Keys', 'Email', 'Processing', 'Destinations', 'Erasure'] as const;
  let group = $state<(typeof groups)[number]>('Keys');
  import Keys from './Keys.svelte';
  import Processing from './Processing.svelte';
  import Destinations from './Destinations.svelte';
  import Erasure from './Erasure.svelte';
  let {
    projectId,
    settings,
    onchanged,
    createDestination,
    allowAccessKeys,
    maxRetentionDays,
  }: {
    projectId: string;
    settings: Settings;
    onchanged: () => Promise<void>;
    createDestination?: DestinationCreator;
    allowAccessKeys?: boolean;
    maxRetentionDays?: number;
  } = $props();
  const query = createQuery<ProjectAdminQuery, ProjectAdminQueryVariables>({
    query: ProjectAdminDocument,
    variables: () => ({ id: projectId }),
  });
  const data = $derived(query.data?.project.id === projectId ? query.data.project : undefined);
  async function refresh() {
    await query.refetch();
    if (query.error) throw query.error;
  }
</script>

<div class="cm:grid cm:gap-4">
  {#if query.error}<p role="alert" class="cm-error">{errorMessage(query.error)}</p>{/if}
  {#if data}
    <nav aria-label="Settings categories" class="cm-buttons">
      {#each groups as name}<Button
          variant={group === name ? 'secondary' : 'ghost'}
          size="sm"
          aria-pressed={group === name}
          onclick={() => (group = name)}>{name}</Button
        >{/each}
    </nav>
    {#if group === 'Keys'}{#key projectId}<Keys
          {projectId}
          {data}
          onrefresh={refresh}
          {allowAccessKeys}
        />{/key}
    {:else if group === 'Email'}{#key projectId}<Email {projectId} />{/key}
    {:else if group === 'Processing'}<Processing
        {projectId}
        {settings}
        {onchanged}
        {maxRetentionDays}
      />
    {:else if group === 'Destinations'}<Destinations
        {projectId}
        destinations={data.destinations}
        onrefresh={refresh}
        {createDestination}
      />
    {:else}<Erasure {projectId} {onchanged} />{/if}
  {:else if !query.error}<p role="status" class="cm-empty">Loading project settings…</p>{/if}
</div>
