<script lang="ts">
  import { untrack } from 'svelte';
  import { createQuery, createMutation } from 'cachebay/svelte';
  import { EmailProviderStreamsDocument, SaveEmailStreamDocument } from '../graphql/generated';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import { createAction } from '../ui/action.svelte';
  import Button from '../ui/Button.svelte';
  import EditorDialog from '../ui/EditorDialog.svelte';
  import type { EmailStream } from '../campaigns/types';
  let {
    projectId,
    adapter,
    initial,
    oncancel,
    onsaved,
  }: {
    projectId: string;
    adapter: string;
    initial?: EmailStream;
    oncancel: () => void;
    onsaved: () => Promise<void>;
  } = $props();
  const list = createQuery({
    query: EmailProviderStreamsDocument,
    variables: () => ({ id: projectId, adapter }),
  });
  const streams = $derived(
    (list.data?.project.emailProviderStreams ?? []) as {
      id: string;
      name: string;
      class: EmailStream['class'];
    }[],
  );
  let name = $state(untrack(() => initial?.name ?? '')),
    key = $state(untrack(() => initial?.key ?? '')),
    external = $state(untrack(() => initial?.external_id ?? ''));
  const selected = $derived(streams.find((s) => s.id === external));
  const action = createAction(),
    mutation = createMutation({ query: SaveEmailStreamDocument });
  function submit(e: SubmitEvent) {
    e.preventDefault();
    void action.run(async () => {
      if (!selected) throw Error('Choose a provider stream.');
      dataOrThrow(
        await mutation.execute({
          id: projectId,
          definition: { key, name, adapter, class: selected.class, external_id: external },
        }),
      );
      await onsaved();
    });
  }
</script>

<EditorDialog
  label={initial ? 'Edit email stream' : 'Connect email stream'}
  busy={action.busy}
  {oncancel}
>
  <form class="cm-fields cm-panel-body" onsubmit={submit}>
    <label>Name<input required bind:value={name} /></label>
    <label
      >Stream key<input
        required
        disabled={!!initial}
        pattern="[a-zA-Z0-9_.\-]+"
        maxlength="100"
        bind:value={key}
      /></label
    >
    <label
      >Provider stream<select required bind:value={external}
        ><option value="">Choose a stream</option>
        {#each streams.filter((s) => !initial || initial.class === s.class) as s}<option
            value={s.id}>{s.name} · {s.class}</option
          >{/each}</select
      ></label
    >
    {#if list.error || action.error}<p role="alert" class="cm-error">
        {action.error || errorMessage(list.error)}
      </p>{/if}
    <div class="cm-buttons">
      <Button variant="secondary" disabled={action.busy} onclick={oncancel}>Cancel</Button>
      <Button type="submit" disabled={!selected || action.busy}>Save stream</Button>
    </div>
  </form>
</EditorDialog>
