<script lang="ts">
  import { createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import { createAction } from '../ui/action.svelte';
  import { dataOrThrow } from '../graphql/errors';
  import IssuedKey from './IssuedKey.svelte';
  import {
    IssueWriteKeyDocument,
    IssueAccessKeyDocument,
    RevealWriteKeyDocument,
    RememberWriteKeyDocument,
    type RevealWriteKeyMutation,
    type RevealWriteKeyMutationVariables,
    type RememberWriteKeyMutation,
    type RememberWriteKeyMutationVariables,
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
  const reveal = createMutation<RevealWriteKeyMutation, RevealWriteKeyMutationVariables>({
    query: RevealWriteKeyDocument,
  });
  const remember = createMutation<RememberWriteKeyMutation, RememberWriteKeyMutationVariables>({
    query: RememberWriteKeyDocument,
  });
  type WriteKey = ProjectAdminQuery['project']['writeKeys'][number];
  const sources = $derived.by(() => {
    const groups = new Map<string, { active: WriteKey[]; revoked: WriteKey[] }>();
    for (const key of [...data.writeKeys].reverse()) {
      const group = groups.get(key.source) ?? { active: [], revoked: [] };
      group[key.revokedAt ? 'revoked' : 'active'].push(key);
      groups.set(key.source, group);
    }
    return groups;
  });
  let restoring = $state('');
  let original = $state('');
  let confirmRevoke = $state('');
  let source = $state('');
  let accessName = $state('');
  let role = $state<ProjectRole>('READER');
  let issued = $state('');
  function createWrite(event: SubmitEvent) {
    event.preventDefault();
    issue(source);
  }
  function issue(name: string) {
    void action.run(async () => {
      const result = dataOrThrow<IssueWriteKeyMutation>(
        await issueWrite.execute({ projectId, source: name }),
      );
      issued = result.issueWriteKey.token;
      source = '';
      await onrefresh();
    });
  }
  function show(id: string) {
    void action.run(async () => {
      const { revealWriteKey } = dataOrThrow<RevealWriteKeyMutation>(
        await reveal.execute({ projectId, id }),
      );
      if (!revealWriteKey) throw new Error('This key is no longer available.');
      issued = revealWriteKey;
    });
  }
  function restore(event: SubmitEvent, id: string) {
    event.preventDefault();
    void action.run(async () => {
      const result = dataOrThrow<RememberWriteKeyMutation>(
        await remember.execute({ projectId, id, token: original.trim() }),
      );
      if (!result.rememberWriteKey) throw new Error('The token does not match this active key.');
      original = restoring = '';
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
      if (kind === 'write') {
        dataOrThrow(await revokeWrite.execute({ projectId, id }));
        issued = confirmRevoke = '';
      } else dataOrThrow(await revokeAccess.execute({ projectId, id }));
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
    repeatable={issued.startsWith('cmw_') && data.writeKeyCopiesEnabled}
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
    {#each sources as [name, group] (name)}
      <section aria-label={name} class="cm-panel-body cm:grid cm:gap-2 cm:border-t cm:border-line">
        <div class="cm:flex cm:flex-wrap cm:items-center cm:justify-between cm:gap-2">
          <h3>{name}</h3>
          <Button size="sm" variant="secondary" onclick={() => issue(name)}
            >Issue replacement</Button
          >
        </div>
        {#each group.active as key (key.id)}
          <div class="cm:flex cm:flex-wrap cm:items-center cm:gap-2">
            {@render status(null)} <code>{key.id.slice(0, 8)}</code>
            <time datetime={key.createdAt}>{new Date(key.createdAt).toLocaleDateString()}</time>
            {#if key.hasCopy}
              <Button variant="ghost" size="sm" onclick={() => show(key.id)}>Show key</Button>
            {:else if data.writeKeyCopiesEnabled}
              <Button
                variant="ghost"
                size="sm"
                onclick={() => {
                  restoring = key.id;
                  original = '';
                }}>Restore copy</Button
              >
            {/if}
            <Button
              variant="danger-ghost"
              size="sm"
              onclick={() => {
                confirmRevoke = key.id;
              }}>Revoke</Button
            >
          </div>
          {#if restoring === key.id}
            <form
              onsubmit={(event) => restore(event, key.id)}
              class="cm:flex cm:flex-wrap cm:items-end cm:gap-2"
            >
              <label
                >Existing write key<input
                  bind:value={original}
                  autocomplete="off"
                  required
                /></label
              >
              <Button type="submit">Save copy</Button>
              <Button
                variant="ghost"
                onclick={() => {
                  restoring = original = '';
                }}>Cancel</Button
              >
            </form>
          {/if}
          {#if confirmRevoke === key.id}
            <div>
              <p>Apps using {name} key {key.id.slice(0, 8)} will stop sending events.</p>
              <Button variant="danger-ghost" onclick={() => revoke('write', key.id)}
                >Confirm revoke</Button
              >
              <Button
                variant="ghost"
                onclick={() => {
                  confirmRevoke = '';
                }}>Cancel</Button
              >
            </div>
          {/if}
        {/each}
        {#if group.revoked.length}
          <details>
            <summary>Revoked keys ({group.revoked.length})</summary>
            {#each group.revoked as key (key.id)}<p>
                <code>{key.id.slice(0, 8)}</code> · {new Date(key.revokedAt!).toLocaleDateString()}
              </p>{/each}
          </details>
        {/if}
      </section>
    {/each}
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
