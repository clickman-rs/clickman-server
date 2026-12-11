<script lang="ts">
  import { createQuery, createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import { createAction } from '../ui/action.svelte';
  import { pollVisible } from '../graphql/poll.svelte';
  import {
    SegmentsDocument,
    SaveSegmentDocument,
    DeleteSegmentDocument,
    RetrySegmentBatchDocument,
    type SegmentsQuery,
    type SegmentsQueryVariables,
    type SaveSegmentMutation,
    type SaveSegmentMutationVariables,
    type DeleteSegmentMutation,
    type DeleteSegmentMutationVariables,
    type RetrySegmentBatchMutation,
    type RetrySegmentBatchMutationVariables,
  } from '../graphql/generated';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import type { WebhookCreator, EditorRoute, OpenEditor } from '../types';
  import SegmentForm from './SegmentForm.svelte';
  import WebhooksPanel from './WebhooksPanel.svelte';
  let {
    projectId,
    canAdmin,
    funnels,
    createWebhook,
    editor,
    openEditor,
    onfunnelschanged,
  }: {
    projectId: string;
    canAdmin: boolean;
    funnels: { key: string; name: string }[];
    createWebhook?: WebhookCreator;
    editor?: EditorRoute;
    openEditor: OpenEditor;
    onfunnelschanged: () => Promise<void>;
  } = $props();
  type Segment = SegmentsQuery['project']['segments'][number];
  const query = createQuery<SegmentsQuery, SegmentsQueryVariables>({
    query: SegmentsDocument,
    variables: () => ({ id: projectId }),
  });
  const save = createMutation<SaveSegmentMutation, SaveSegmentMutationVariables>({
    query: SaveSegmentDocument,
  });
  const remove = createMutation<DeleteSegmentMutation, DeleteSegmentMutationVariables>({
    query: DeleteSegmentDocument,
  });
  const action = createAction();
  const retry = createMutation<RetrySegmentBatchMutation, RetrySegmentBatchMutationVariables>({
    query: RetrySegmentBatchDocument,
  });
  let notice = $state('');
  let hooksPanel = $state<{ reload: () => Promise<void> } | undefined>();
  const segments = $derived(
    query.data?.project.id === projectId ? query.data.project.segments : [],
  );
  const worker = $derived(
    query.data?.project.id === projectId ? query.data.segmentWorkerStatus : undefined,
  );
  const stopped = $derived(worker?.failures.filter((failure) => !failure.nextAt) ?? []);
  const selected = $derived(
    typeof editor === 'object'
      ? segments.find((s) => typeof editor === 'object' && s.id === editor.id)
      : undefined,
  );
  pollVisible(
    query,
    () => true,
    (cause) => (notice = errorMessage(cause)),
  );
  export async function reload() {
    await Promise.all([query.refetch(), hooksPanel?.reload()]);
    if (query.error) throw query.error;
    notice = '';
  }
  async function toggle(segment: Segment) {
    if (!canAdmin) return;
    await action.run(async () => {
      dataOrThrow(
        await save.execute({
          projectId,
          definition: segment.definition,
          enabled: !segment.enabled,
          fireExisting: segment.fireExisting,
        }),
      );
      await reload();
    });
  }
  async function retryBatch(id: string) {
    if (!canAdmin) return;
    await action.run(async () => {
      dataOrThrow(await retry.execute({ projectId, id }));
      await reload();
    });
  }
  async function deleteSegment(id: string) {
    if (!canAdmin) return;
    await action.run(async () => {
      dataOrThrow(await remove.execute({ projectId, id }));
      await reload();
    });
  }
</script>

{#if action.error || notice || query.error}<div role="alert" class="cm-error cm:mb-4">
    {action.error || notice || errorMessage(query.error)}
  </div>{/if}
{#if editor}
  <div class="cm-back">
    <Button size="sm" variant="ghost" onclick={() => openEditor()}>← Segments</Button>
  </div>
  {#if !canAdmin}<p class="cm-empty">Project administrator access required.</p>
  {:else if editor === 'new' || selected}<SegmentForm
      {projectId}
      {funnels}
      {onfunnelschanged}
      segment={selected}
      onsaved={async () => {
        await reload();
        openEditor();
      }}
      oncancel={() => openEditor()}
    />
  {:else}<p class="cm-empty">{query.data ? 'Segment not found.' : 'Loading segment…'}</p>{/if}
{:else}
  <div class="cm-titlebar">
    <div>
      <h1>Segments</h1>
      <p class="cm-note">Saved audiences, funnel stages and time-based follow-ups.</p>
    </div>
    {#if canAdmin}<Button onclick={() => openEditor('new')}>+ New segment</Button>{/if}
  </div>
  <div class="cm:grid cm:gap-4">
    {#if worker && (worker.pending || worker.building)}
      <p role="status" class="cm-note">
        {[
          worker.pending &&
            `${worker.pending} ${worker.pending === 1 ? 'event' : 'events'} waiting`,
          worker.oldest && `oldest at ${new Date(worker.oldest).toLocaleString()}`,
          worker.building &&
            `${worker.building} ${worker.building === 1 ? 'segment' : 'segments'} rebuilding`,
        ]
          .filter(Boolean)
          .join(' · ')}
      </p>
    {/if}
    {#each stopped as failure (failure.id)}
      <div class="cm-error cm:flex cm:flex-wrap cm:items-center cm:justify-between cm:gap-3">
        <span role="alert">{failure.error} ({failure.lane}, {failure.attempts} attempts)</span>
        {#if canAdmin}<Button
            variant="secondary"
            size="sm"
            disabled={action.busy}
            onclick={() => retryBatch(failure.id)}>Retry</Button
          >{/if}
      </div>
    {/each}
    {#if segments.length}
      <Panel title="Saved segments">
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (The named scroll region needs keyboard focus to expose off-screen columns.) -->
        <div class="cm-flush" role="region" aria-label="Saved segments" tabindex="0">
          <table class="cm:min-w-[600px]">
            <thead
              ><tr
                ><th>Segment</th><th class="cm:text-right">Members</th><th>Status</th><th
                  >Evaluated</th
                >{#if canAdmin}<th><span class="cm:sr-only">Actions</span></th>{/if}</tr
              ></thead
            ><tbody>
              {#each segments as segment (segment.id)}<tr
                  ><td class="cm:min-w-56"
                    ><span class="cm:font-medium">{segment.name}</span><span
                      class="cm:block cm:text-xs cm:text-muted">{segment.key}</span
                    ></td
                  ><td class="cm:text-right">{segment.members.toLocaleString()}</td><td
                    ><span
                      class="cm:inline-flex cm:items-center cm:gap-1.5 {segment.enabled
                        ? ''
                        : 'cm:text-muted'}"
                      ><span
                        aria-hidden="true"
                        class="cm:size-1.5 cm:rounded-full {segment.enabled
                          ? 'cm:bg-brand'
                          : 'cm:bg-line'}"
                      ></span>{segment.enabled ? 'Active' : 'Paused'}</span
                    ></td
                  ><td class="cm:text-muted"
                    >{segment.evaluatedAt
                      ? new Date(segment.evaluatedAt).toLocaleString()
                      : 'Waiting for evaluation'}</td
                  >{#if canAdmin}<td
                      ><div class="cm:flex cm:justify-end cm:gap-1">
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={action.busy}
                          onclick={() => openEditor({ id: segment.id })}>Edit</Button
                        ><Button
                          variant="ghost"
                          size="sm"
                          disabled={action.busy}
                          onclick={() => toggle(segment)}
                          >{segment.enabled ? 'Pause' : 'Resume'}</Button
                        ><Button
                          variant="danger-ghost"
                          size="sm"
                          disabled={action.busy}
                          onclick={() => deleteSegment(segment.id)}>Delete</Button
                        >
                      </div></td
                    >{/if}</tr
                >{/each}
            </tbody>
          </table>
        </div>
      </Panel>
    {:else}<p class="cm-surface cm-empty">
        {query.data
          ? 'No segments yet. Create an audience to follow people through a funnel.'
          : 'Loading segments…'}
      </p>{/if}

    {#if canAdmin}<WebhooksPanel
        bind:this={hooksPanel}
        {projectId}
        {segments}
        {funnels}
        {onfunnelschanged}
        onsegmentschanged={reload}
        {canAdmin}
        {action}
        {createWebhook}
      />{/if}
  </div>
{/if}
