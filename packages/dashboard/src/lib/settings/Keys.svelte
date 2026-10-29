<script lang="ts">
  import { createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import { createAction } from '../ui/action.svelte';
  import { dataOrThrow } from '../graphql/errors';
  import IssuedKey from './IssuedKey.svelte';
  import {
    IssueWriteKeyDocument,
    IssueAccessKeyDocument,
    RevokeWriteKeyDocument,
    RevokeAccessKeyDocument,
    type IssueWriteKeyMutation,
    type IssueWriteKeyMutationVariables,
    type IssueAccessKeyMutation,
    type IssueAccessKeyMutationVariables,
    type RevokeWriteKeyMutation,
    type RevokeWriteKeyMutationVariables,
    type RevokeAccessKeyMutation,
    type RevokeAccessKeyMutationVariables,
    type ProjectAdminQuery,
    type ProjectRole,
  } from '../graphql/generated';
  let {
    projectId,
    data,
    onrefresh,
    allowAccessKeys = true,
  }: {
    projectId: string;
    data: ProjectAdminQuery['project'];
    onrefresh: () => Promise<void>;
    allowAccessKeys?: boolean;
  } = $props();
  const action = createAction();
  const issueWrite = createMutation<IssueWriteKeyMutation, IssueWriteKeyMutationVariables>({
    query: IssueWriteKeyDocument,
  });
  const issueAccess = createMutation<IssueAccessKeyMutation, IssueAccessKeyMutationVariables>({
    query: IssueAccessKeyDocument,
  });
  const revokeWrite = createMutation<RevokeWriteKeyMutation, RevokeWriteKeyMutationVariables>({
    query: RevokeWriteKeyDocument,
  });
  const revokeAccess = createMutation<RevokeAccessKeyMutation, RevokeAccessKeyMutationVariables>({
    query: RevokeAccessKeyDocument,
  });
  let source = $state('');
  let accessName = $state('');
  let role = $state<ProjectRole>('READER');
  let issued = $state('');
  function createWrite(event: SubmitEvent) {
    event.preventDefault();
    void action.run(async () => {
      const result = dataOrThrow<IssueWriteKeyMutation>(
        await issueWrite.execute({ projectId, source }),
      );
      issued = result.issueWriteKey.token;
      source = '';
      await onrefresh();
    });
  }
  function createAccess(event: SubmitEvent) {
    event.preventDefault();
    void action.run(async () => {
      const result = dataOrThrow<IssueAccessKeyMutation>(
        await issueAccess.execute({ projectId, name: accessName, role }),
      );
      issued = result.issueAccessKey.token;
      accessName = '';
      await onrefresh();
    });
  }
  function revoke(kind: 'write' | 'access', id: string) {
    void action.run(async () => {
      if (kind === 'write') dataOrThrow(await revokeWrite.execute({ projectId, id }));
      else dataOrThrow(await revokeAccess.execute({ projectId, id }));
      await onrefresh();
    });
  }
</script>

{#snippet status(revokedAt: unknown)}<span
    class="cm:inline-flex cm:items-center cm:gap-1.5 {revokedAt ? 'cm:text-muted' : ''}"
    ><span
      aria-hidden="true"
      class="cm:size-1.5 cm:rounded-full {revokedAt ? 'cm:bg-line' : 'cm:bg-brand'}"
    ></span>{revokedAt ? 'Revoked' : 'Active'}</span
  >{/snippet}

{#if action.error}<p role="alert" class="cm-error">{action.error}</p>{/if}
{#if issued}<IssuedKey
    value={issued}
    ondismiss={() => {
      issued = '';
    }}
  />{/if}
<fieldset disabled={action.busy} class="cm:grid cm:gap-4">
  <Panel title="Event sources" note="Give each application its own write key.">
    <form onsubmit={createWrite} class="cm-panel-body cm:flex cm:flex-wrap cm:items-end cm:gap-2">
      <label class="cm:min-w-48 cm:flex-1"
        >Source name<input bind:value={source} placeholder="ios" required maxlength="200" /></label
      ><Button type="submit" disabled={action.busy}>Create write key</Button>
    </form>
    {#if data.writeKeys.length}<div class="cm-flush">
        <table>
          <thead
            ><tr><th>Source</th><th>Status</th><th><span class="cm:sr-only">Actions</span></th></tr
            ></thead
          ><tbody
            >{#each data.writeKeys as key (key.id)}<tr
                ><td class="cm:font-medium">{key.source}</td><td>{@render status(key.revokedAt)}</td
                ><td class="cm:text-right"
                  >{#if !key.revokedAt}<Button
                      variant="danger-ghost"
                      size="sm"
                      disabled={action.busy}
                      onclick={() => revoke('write', key.id)}>Revoke</Button
                    >{/if}</td
                ></tr
              >{/each}</tbody
          >
        </table>
      </div>{/if}
  </Panel>
  {#if allowAccessKeys}<Panel
      title="Project access"
      note="Reader keys can view reports. Admin keys can manage this project."
    >
      <form
        onsubmit={createAccess}
        class="cm-panel-body cm:grid cm:items-end cm:gap-2 cm:sm:grid-cols-[1fr_10rem_auto]"
      >
        <label>Key name<input bind:value={accessName} placeholder="Product team" required /></label
        ><label
          >Role<select bind:value={role}
            ><option value="READER">Reader</option><option value="ADMIN">Admin</option></select
          ></label
        ><Button type="submit" disabled={action.busy}>Create access key</Button>
      </form>
      {#if data.accessKeys.length}<div class="cm-flush">
          <table>
            <thead
              ><tr
                ><th>Name</th><th>Role</th><th>Status</th><th
                  ><span class="cm:sr-only">Actions</span></th
                ></tr
              ></thead
            ><tbody
              >{#each data.accessKeys as key (key.id)}<tr
                  ><td class="cm:font-medium">{key.name}</td><td class="cm:text-muted cm:capitalize"
                    >{key.role.toLowerCase()}</td
                  ><td>{@render status(key.revokedAt)}</td><td class="cm:text-right"
                    >{#if !key.revokedAt}<Button
                        variant="danger-ghost"
                        size="sm"
                        disabled={action.busy}
                        onclick={() => revoke('access', key.id)}>Revoke</Button
                      >{/if}</td
                  ></tr
                >{/each}</tbody
            >
          </table>
        </div>{/if}
    </Panel>{/if}
</fieldset>
