<script lang="ts">
  import { createQuery, createMutation } from 'cachebay/svelte';
  import { EmailSettingsDocument, SaveEmailCredentialDocument } from '../graphql/generated';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import { createAction } from '../ui/action.svelte';
  import Button from '../ui/Button.svelte';
  import StreamBinding from './StreamBinding.svelte';
  import type { EmailSettings, EmailStream } from '../campaigns/types';
  let { projectId }: { projectId: string } = $props();
  const query = createQuery({ query: EmailSettingsDocument, variables: () => ({ id: projectId }) });
  const settings = $derived(query.data?.project.emailSettings as EmailSettings | undefined);
  let provider = $state('postmark'),
    token = $state(''),
    editing = $state<EmailStream | 'new' | null>(null);
  const connection = $derived(settings?.providers.find((p) => p.key === provider));
  const save = createMutation({ query: SaveEmailCredentialDocument }),
    action = createAction();
  async function refresh() {
    await query.refetch();
    if (query.error) throw query.error;
  }
  function credential(e: SubmitEvent) {
    e.preventDefault();
    void action.run(async () => {
      dataOrThrow(await save.execute({ id: projectId, adapter: provider, token }));
      token = '';
      await refresh();
    });
  }
</script>

{#if query.error || action.error}<p role="alert" class="cm-error">
    {action.error || errorMessage(query.error)}
  </p>{/if}
{#if settings}
  <section class="cm-surface">
    <header class="cm-panel-head"><h2>Email connection</h2></header>
    <form class="cm-panel-body cm-fields" onsubmit={credential}>
      <label
        >Provider<select
          bind:value={provider}
          onchange={() => {
            token = '';
            editing = null;
          }}
        >
          {#each settings.providers as p}<option value={p.key}
              >{p.key === 'postmark' ? 'Postmark' : p.key}</option
            >{/each}
        </select></label
      >
      <label
        >Server API token<input
          type="password"
          autocomplete="new-password"
          bind:value={token}
          required
          placeholder={connection?.source === 'environment'
            ? 'Set by environment'
            : connection?.source === 'stored'
              ? 'Saved · enter a replacement'
              : 'Enter server token'}
          disabled={connection?.source === 'environment' || action.busy}
        /></label
      >
      {#if connection?.source !== 'environment'}<div>
          <Button type="submit" disabled={action.busy || !token.trim()}>Save credential</Button>
        </div>{/if}
    </form>
  </section>
  <section class="cm-surface">
    <header class="cm-panel-head">
      <h2>Message streams</h2>
      <Button
        variant="secondary"
        disabled={!connection || connection.source === 'missing'}
        onclick={() => (editing = 'new')}>+ Connect stream</Button
      >
    </header>
    <table>
      <thead><tr><th>Project stream</th><th>Type</th><th>Provider stream</th><th></th></tr></thead
      ><tbody>
        {#each settings.streams as s}<tr
            ><td>{s.name}</td><td>{s.class}</td><td>{s.adapter} · {s.external_id}</td>
            <td
              ><Button
                variant="ghost"
                onclick={() => {
                  editing = s;
                  provider = s.adapter;
                }}>Edit</Button
              ></td
            ></tr
          >
        {:else}<tr><td colspan="4" class="cm-empty">No connected streams</td></tr>{/each}
      </tbody>
    </table>
  </section>
  {#if editing}{#key editing}<StreamBinding
        {projectId}
        adapter={provider}
        initial={editing === 'new' ? undefined : editing}
        oncancel={() => (editing = null)}
        onsaved={async () => {
          await refresh();
          editing = null;
        }}
      />{/key}{/if}
{/if}
