<script lang="ts">
  import { createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import {
    SaveFunnelDocument,
    DeleteFunnelDocument,
    type SaveFunnelMutation,
    type SaveFunnelMutationVariables,
    type DeleteFunnelMutation,
    type DeleteFunnelMutationVariables,
  } from '../graphql/generated';
  import { elapsed, number, percentage, type FunnelReport } from '../reports';
  import { createAction } from '../ui/action.svelte';
  import { dataOrThrow } from '../graphql/errors';
  import FunnelEditor from './FunnelEditor.svelte';
  import type { FunnelDefinition } from '../client/types';
  let {
    projectId,
    canAdmin,
    definitions,
    reports,
    onchanged,
  }: {
    projectId: string;
    canAdmin: boolean;
    definitions: { id: string; key: string; name: string; definition: unknown }[];
    reports: FunnelReport[];
    onchanged: () => Promise<void>;
  } = $props();
  const save = createMutation<SaveFunnelMutation, SaveFunnelMutationVariables>({
    query: SaveFunnelDocument,
  });
  const remove = createMutation<DeleteFunnelMutation, DeleteFunnelMutationVariables>({
    query: DeleteFunnelDocument,
  });
  const action = createAction();
  type Definition = (typeof definitions)[number];
  let draft = $state<{ funnel?: Definition } | null>(null);
  async function submit(definition: FunnelDefinition) {
    if (!canAdmin) return;
    await action.run(async () => {
      dataOrThrow<SaveFunnelMutation>(await save.execute({ projectId, definition }));
      await onchanged();
      draft = null;
    });
  }
  async function deleteFunnel(key: string) {
    if (!canAdmin) return;
    await action.run(async () => {
      dataOrThrow<DeleteFunnelMutation>(await remove.execute({ projectId, key }));
      await onchanged();
      if (draft?.funnel?.key === key) draft = null;
    });
  }
  const terms = (definition: unknown) => {
    const { range = '90d', window = '7d' } = definition as { range?: string; window?: string };
    return `People entering in the last ${range}, converting within ${window}`;
  };
</script>

<div class="cm:mb-4 cm:flex cm:flex-wrap cm:items-center cm:justify-between cm:gap-3">
  <p class="cm:text-muted">Follow an ordered path from the first action to conversion.</p>
  {#if canAdmin}<Button
      variant="secondary"
      size="sm"
      disabled={action.busy}
      onclick={() => (draft = draft && !draft.funnel ? null : {})}>+ New funnel</Button
    >{/if}
</div>
{#if action.error}<div role="alert" class="cm-error cm:mb-4">{action.error}</div>{/if}
{#if draft && canAdmin}
  {#key draft.funnel?.id ?? 'new'}
    <FunnelEditor
      definition={draft.funnel?.definition as FunnelDefinition | undefined}
      busy={action.busy}
      onsave={submit}
      oncancel={() => (draft = null)}
    />
  {/key}
{/if}
{#if !definitions.length && !draft}<p class="cm-surface cm-empty">
    {canAdmin ? 'No funnels yet. Create one to measure conversion.' : 'No funnels yet.'}
  </p>{/if}
<div class="cm:grid cm:gap-4">
  {#each definitions as definition (definition.id)}
    {@const report = reports.find((r) => r.key === definition.key)}
    <Panel title={definition.name} note={terms(definition.definition)} label={definition.name}>
      {#snippet actions()}{#if canAdmin}<Button
            variant="ghost"
            size="sm"
            disabled={action.busy}
            onclick={() => (draft = { funnel: definition })}>Edit</Button
          ><Button
            variant="danger-ghost"
            size="sm"
            disabled={action.busy}
            onclick={() => deleteFunnel(definition.key)}>Delete</Button
          >{/if}{/snippet}
      <div class="cm-panel-body">
        {#if report}
          {@const entrants = report.steps[0]?.actors ?? 0}
          <!-- One grid for every step, so the bars line up whatever the figures beside them. -->
          <ol
            class="cm:grid cm:gap-x-4 cm:gap-y-3 cm:sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_auto]"
          >
            {#each report.steps as step, i (i)}
              <li class="cm:grid cm:items-center cm:gap-1 cm:sm:col-span-3 cm:sm:grid-cols-subgrid">
                <div class="cm:min-w-0">
                  <span class="cm:text-xs cm:text-muted">Step {i + 1}</span>
                  <p class="cm:truncate cm:font-medium" title={step.events.join(' / ')}>
                    {step.events.join(' / ')}
                  </p>
                </div>
                <div class="cm:h-5 cm:overflow-hidden cm:rounded-md cm:bg-brand-light">
                  <div
                    class="cm:h-full cm:rounded-md cm:bg-brand"
                    style:width="{entrants ? Math.max(0.5, (step.actors / entrants) * 100) : 0}%"
                  ></div>
                </div>
                <div class="cm:whitespace-nowrap cm:sm:text-right">
                  <span class="cm:font-semibold cm:tabular-nums">{number(step.actors)}</span>
                  <p class="cm:text-xs cm:text-muted">
                    {`${percentage(step.actors, entrants)} of entrants${step.median_seconds === null ? '' : ` · ${elapsed(step.median_seconds)} median`}`}
                  </p>
                </div>
              </li>
            {/each}
          </ol>
          {#if report.breakdown.length}<div class="cm:mt-5">
              <h3 class="cm:mb-2">By {report.breakdown_key}</h3>
              <div class="cm:overflow-x-auto cm:rounded-lg cm:border cm:border-line">
                <table>
                  <thead
                    ><tr
                      ><th>Value</th>{#each report.steps as _, i (i)}<th class="cm:text-right"
                          >Step {i + 1}</th
                        >{/each}</tr
                    ></thead
                  ><tbody
                    >{#each report.breakdown as row, r (r)}<tr
                        ><td>{String(row.value ?? 'Missing')}</td
                        >{#each row.actors as count, i (i)}<td class="cm:text-right"
                            >{number(count)}</td
                          >{/each}</tr
                      >{/each}</tbody
                  >
                </table>
              </div>
            </div>{/if}
        {:else}<p class="cm:text-muted">
            This funnel will be computed on the next report refresh.
          </p>{/if}
      </div>
    </Panel>
  {/each}
</div>
