<script lang="ts">
  import { createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import {
    CreateProjectDocument,
    type CreateProjectMutation,
    type CreateProjectMutationVariables,
  } from '../graphql/generated';

  let {
    busy = $bindable(false),
    oncreated,
    oncancel,
  }: {
    busy?: boolean;
    oncreated: (id: string) => Promise<void>;
    oncancel?: () => void;
  } = $props();
  const create = createMutation<CreateProjectMutation, CreateProjectMutationVariables>({
    query: CreateProjectDocument,
  });
  let name = $state('');
  let slug = $state('');
  let error = $state('');

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    busy = true;
    error = '';
    try {
      const result = dataOrThrow<CreateProjectMutation>(
        await create.execute({ name: name.trim(), slug: slug.trim() }),
      );
      name = slug = '';
      await oncreated(result.createProject.id);
    } catch (cause) {
      error = errorMessage(cause);
    } finally {
      busy = false;
    }
  }
</script>

<Panel
  title="New project"
  note="Each project has its own events, reports and keys."
  class="cm:mb-4"
>
  <form onsubmit={submit} class="cm-panel-body cm:grid cm:gap-4 cm:sm:grid-cols-2">
    {#if error}<p role="alert" class="cm-error cm:sm:col-span-2">{error}</p>{/if}
    <label
      >Project name<input
        bind:value={name}
        disabled={busy}
        required
        maxlength="200"
        placeholder="My app"
      /></label
    >
    <label
      >Project slug<input
        bind:value={slug}
        disabled={busy}
        required
        maxlength="64"
        pattern="[a-z0-9_\-]+"
        placeholder="my-app"
      /></label
    >
    <div class="cm:flex cm:gap-2 cm:sm:col-span-2">
      <Button type="submit" disabled={busy}>{busy ? 'Creating…' : 'Create project'}</Button>
      {#if oncancel}<Button variant="ghost" disabled={busy} onclick={oncancel}>Cancel</Button>{/if}
    </div>
  </form>
</Panel>
