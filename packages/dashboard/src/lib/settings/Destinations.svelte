<script lang="ts">
  import { untrack } from 'svelte';
  import { createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import { createAction } from '../ui/action.svelte';
  import { dataOrThrow } from '../graphql/errors';
  import type { DestinationCreator } from '../types';
  import {
    SaveDestinationDocument,
    DeleteDestinationDocument,
    type SaveDestinationMutation,
    type SaveDestinationMutationVariables,
    type DeleteDestinationMutation,
    type DeleteDestinationMutationVariables,
    type ProjectAdminQuery,
  } from '../graphql/generated';
  let {
    projectId,
    destinations,
    onrefresh,
    createDestination,
  }: {
    projectId: string;
    destinations: ProjectAdminQuery['project']['destinations'];
    onrefresh: () => Promise<void>;
    createDestination?: DestinationCreator;
  } = $props();
  const action = createAction();
  const saveDestination = createMutation<SaveDestinationMutation, SaveDestinationMutationVariables>(
    { query: SaveDestinationDocument },
  );
  const deleteDestination = createMutation<
    DeleteDestinationMutation,
    DeleteDestinationMutationVariables
  >({ query: DeleteDestinationDocument });
  const credentialPrefix = untrack(
    () => `CLICKMAN_${projectId.replaceAll('-', '').toUpperCase()}_`,
  );
  let destinationName = $state('mixpanel');
  let mixpanelId = $state('');
  let usernameEnv = $state(`${credentialPrefix}MIXPANEL_USERNAME`);
  let secretEnv = $state(`${credentialPrefix}MIXPANEL_SECRET`);
  let username = $state('');
  let secret = $state('');
  let region = $state('us');
  let saved = $state('');
  function addDestination(event: SubmitEvent) {
    event.preventDefault();
    saved = '';
    void action.run(async () => {
      if (createDestination) {
        await createDestination({
          projectId,
          name: destinationName,
          mixpanelProjectId: mixpanelId,
          username,
          secret,
          region,
        });
        username = '';
        secret = '';
      } else
        dataOrThrow(
          await saveDestination.execute({
            projectId,
            name: destinationName,
            config: {
              project_id: mixpanelId,
              username_env: usernameEnv,
              secret_env: secretEnv,
              region,
            },
          }),
        );
      await onrefresh();
      saved = 'Destination saved.';
    });
  }
  function removeDestination(id: string) {
    saved = '';
    void action.run(async () => {
      dataOrThrow(await deleteDestination.execute({ projectId, id }));
      await onrefresh();
    });
  }
</script>

<Panel
  title="Destinations"
  note="Forward sanitized events to Mixpanel. {createDestination
    ? 'Credentials are stored encrypted for this project.'
    : 'Credentials are read from the server environment.'}"
>
  {#if destinations.length}<ul class="cm:border-t cm:border-line">
      {#each destinations as destination (destination.id)}<li
          class="cm:flex cm:items-center cm:justify-between cm:gap-3 cm:border-b cm:border-line cm:px-5 cm:py-2"
        >
          <span
            ><span class="cm:font-medium">{destination.name}</span>
            <span class="cm:text-muted">· {destination.kind}</span></span
          ><Button
            variant="danger-ghost"
            size="sm"
            disabled={action.busy}
            onclick={() => removeDestination(destination.id)}>Remove</Button
          >
        </li>{/each}
    </ul>{/if}
  <form onsubmit={addDestination} class="cm-panel-body {destinations.length ? 'cm:pt-4' : ''}">
    {#if action.error}<p role="alert" class="cm-error cm:mb-4">{action.error}</p>{/if}
    <fieldset disabled={action.busy} class="cm:grid cm:gap-4 cm:sm:grid-cols-2 cm:lg:grid-cols-3">
      <label>Destination name<input bind:value={destinationName} required /></label><label
        >Mixpanel project ID<input bind:value={mixpanelId} required pattern="[0-9]+" /></label
      ><label
        >Region<select bind:value={region}
          ><option value="us">US</option><option value="eu">EU</option><option value="in"
            >India</option
          ></select
        ></label
      >{#if createDestination}<label
          >Service account username<input
            bind:value={username}
            required
            autocomplete="off"
          /></label
        ><label
          >Service account secret<input
            type="password"
            bind:value={secret}
            required
            autocomplete="new-password"
          /></label
        >{:else}<!-- The variable names are long; they get a row of their own. -->
        <div class="cm:grid cm:gap-4 cm:sm:col-span-2 cm:sm:grid-cols-2 cm:lg:col-span-3">
          <label
            >Username environment variable<input
              bind:value={usernameEnv}
              required
              class="cm:font-mono cm:text-xs"
            /></label
          ><label
            >Secret environment variable<input
              bind:value={secretEnv}
              required
              class="cm:font-mono cm:text-xs"
            /></label
          >
        </div>{/if}
      <div class="cm:flex cm:items-center cm:gap-3 cm:sm:col-span-2 cm:lg:col-span-3">
        <Button type="submit" disabled={action.busy}>Save destination</Button>
        {#if saved}<p role="status" class="cm-notice">{saved}</p>{/if}
      </div>
    </fieldset>
  </form>
</Panel>
