<script lang="ts">
  import { createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import { createAction } from '../ui/action.svelte';
  import { dataOrThrow } from '../graphql/errors';
  import {
    EraseActorDocument,
    type EraseActorMutation,
    type EraseActorMutationVariables,
  } from '../graphql/generated';
  let { projectId, onchanged }: { projectId: string; onchanged: () => Promise<void> } = $props();
  const action = createAction();
  const erase = createMutation<EraseActorMutation, EraseActorMutationVariables>({
    query: EraseActorDocument,
  });
  let externalId = $state('');
  let confirmErase = $state(false);
  let saved = $state('');
  function eraseActor(event: SubmitEvent) {
    event.preventDefault();
    if (!confirmErase) return;
    saved = '';
    void action.run(async () => {
      const result = dataOrThrow<EraseActorMutation>(
        await erase.execute({ projectId, externalId }),
      );
      externalId = '';
      confirmErase = false;
      await onchanged();
      saved = result.eraseActor
        ? 'User data erased. Reports will refresh on the next processing cycle.'
        : 'No data found for this user.';
    });
  }
</script>

<Panel
  title="Erase user data"
  note="Removes a user's events and activity from this project. Data already forwarded must be erased at the destination separately."
  danger
>
  <form onsubmit={eraseActor} class="cm-panel-body">
    {#if action.error}<p role="alert" class="cm-error cm:mb-4">{action.error}</p>{/if}
    <fieldset disabled={action.busy} class="cm:grid cm:gap-3">
      <label class="cm:max-w-md"
        >External user ID<input bind:value={externalId} placeholder="user_42" required /></label
      ><label class="cm:flex cm:items-center cm:gap-2 cm:font-normal"
        ><input type="checkbox" bind:checked={confirmErase} />I want to permanently erase this
        user's data.</label
      >
      <div class="cm:flex cm:items-center cm:gap-3">
        <Button type="submit" variant="danger" disabled={!confirmErase || action.busy}
          >Erase data</Button
        >
        {#if saved}<p role="status" class="cm-notice">{saved}</p>{/if}
      </div>
    </fieldset>
  </form>
</Panel>
