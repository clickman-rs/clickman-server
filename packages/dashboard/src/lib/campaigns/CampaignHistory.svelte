<script lang="ts">
  import { createQuery, createMutation } from 'cachebay/svelte';
  import {
    CampaignHistoryDocument,
    RetryCampaignJobDocument,
    type CampaignHistoryQuery,
  } from '../graphql/generated';
  import { errorMessage, dataOrThrow } from '../graphql/errors';
  import { createAction } from '../ui/action.svelte';
  import Button from '../ui/Button.svelte';
  let { projectId, campaignId }: { projectId: string; campaignId: string } = $props();
  let kind = $state('participants'),
    offset = $state(0);
  const tabs = ['participants', 'jobs', 'releases'];
  const query = createQuery<CampaignHistoryQuery>({
    query: CampaignHistoryDocument,
    variables: () => ({ id: projectId, campaign: campaignId, kind, offset }),
  });
  const retry = createMutation({ query: RetryCampaignJobDocument });
  const action = createAction();
  interface HistoryRow {
    id: string;
    recipient: string;
    joined_at?: string;
    step?: string;
    action_key?: string;
    action_name?: string;
    status?: string;
    type?: string;
    next_attempt_at?: string;
    created_at?: string;
    reason?: string;
  }
  const rows = $derived((query.data?.project.campaignHistory ?? []) as HistoryRow[]);
  const date = (v?: string) => (v ? new Date(v).toLocaleString() : '—');
</script>

<section class="cm-surface">
  <header class="cm-panel-head">
    <div class="cm-buttons" aria-label="Activity view">
      {#each tabs as tab}<Button
          size="sm"
          variant={kind === tab ? 'primary' : 'ghost'}
          aria-pressed={kind === tab}
          onclick={() => {
            kind = tab;
            offset = 0;
          }}
          >{tab === 'jobs'
            ? 'Action runs'
            : tab === 'releases'
              ? 'Message deliveries'
              : 'Participants'}</Button
        >{/each}
    </div>
    <Button size="sm" variant="secondary" onclick={() => query.refetch()}>Refresh</Button>
  </header>
  {#if action.error || query.error}<p role="alert" class="cm-error">
      {action.error || errorMessage(query.error)}
    </p>{/if}
  <div class="cm-flush">
    <table>
      <thead
        ><tr
          ><th>Recipient</th>
          {#if kind === 'participants'}<th>Joined</th>{:else}<th>Step</th><th>Action</th><th
              >{kind === 'jobs' ? 'Status' : 'Channel'}</th
            ><th>{kind === 'jobs' ? 'Next attempt' : 'Created'}</th><th>Details</th>{/if}
        </tr></thead
      ><tbody>
        {#each rows as row}<tr
            ><td>{row.recipient}</td>{#if kind === 'participants'}<td>{date(row.joined_at)}</td
              >{:else}
              <td>{row.step}</td><td>{row.action_name ?? row.action_key}</td><td
                >{row.status ?? row.type}</td
              ><td>{date(row.next_attempt_at ?? row.created_at)}</td>
              <td
                ><details>
                  <summary>View details</summary>
                  <pre>{JSON.stringify(row, null, 2)}</pre>
                </details>
                {#if kind === 'jobs' && row.status === 'failed' && row.reason !== 'email bounced'}<Button
                    size="sm"
                    variant="secondary"
                    disabled={action.busy}
                    onclick={() =>
                      action.run(async () => {
                        dataOrThrow(await retry.execute({ id: projectId, job: row.id }));
                        await query.refetch();
                      })}>Retry job</Button
                  >{/if}
              </td>{/if}</tr
          >
        {:else}<tr
            ><td colspan="6" class="cm-empty">{query.data ? 'No ' + kind + ' yet.' : 'Loading…'}</td
            ></tr
          >{/each}
      </tbody>
    </table>
  </div>
  {#if offset || rows.length === 100}<footer class="cm-panel-head">
      <Button size="sm" variant="secondary" disabled={!offset} onclick={() => (offset -= 100)}
        >Previous</Button
      ><Button
        size="sm"
        variant="secondary"
        disabled={rows.length < 100}
        onclick={() => (offset += 100)}>Next</Button
      >
    </footer>{/if}
</section>
