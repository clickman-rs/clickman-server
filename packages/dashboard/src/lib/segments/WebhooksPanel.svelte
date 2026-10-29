<script lang="ts">
  import { createQuery, createMutation } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import type { createAction } from '../ui/action.svelte';
  import { pollVisible } from '../graphql/poll.svelte';
  import {
    WebhooksDocument,
    SaveWebhookDocument,
    DeleteWebhookDocument,
    ReplayWebhookDocument,
    type WebhooksQuery,
    type WebhooksQueryVariables,
    type SaveWebhookMutation,
    type SaveWebhookMutationVariables,
    type DeleteWebhookMutation,
    type DeleteWebhookMutationVariables,
    type ReplayWebhookMutation,
    type ReplayWebhookMutationVariables,
  } from '../graphql/generated';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import type { WebhookCreator } from '../types';
  let {
    projectId,
    segments,
    canAdmin,
    action,
    createWebhook,
  }: {
    projectId: string;
    segments: { id: string; name: string }[];
    canAdmin: boolean;
    action: ReturnType<typeof createAction>;
    createWebhook?: WebhookCreator;
  } = $props();
  const uid = $props.id();
  let notice = $state('');
  const hooks = createQuery<WebhooksQuery, WebhooksQueryVariables>({
    query: WebhooksDocument,
    variables: () => ({ id: projectId }),
    enabled: () => canAdmin,
  });
  const saveHook = createMutation<SaveWebhookMutation, SaveWebhookMutationVariables>({
    query: SaveWebhookDocument,
  });
  const removeHook = createMutation<DeleteWebhookMutation, DeleteWebhookMutationVariables>({
    query: DeleteWebhookDocument,
  });
  const replay = createMutation<ReplayWebhookMutation, ReplayWebhookMutationVariables>({
    query: ReplayWebhookDocument,
  });
  let hookSegment = $state('');
  let hookName = $state('');
  let hookKind = $state('webhook');
  let hookUrl = $state('');
  let signing = $state('');

  const webhooks = $derived(
    canAdmin && hooks.data?.project.id === projectId ? hooks.data.project.webhooks : [],
  );
  const logs = $derived(
    canAdmin && hooks.data?.project.id === projectId ? hooks.data.project.webhookLogs : [],
  );
  pollVisible(
    hooks,
    () => canAdmin,
    (cause) => (notice = errorMessage(cause)),
  );
  export async function reload() {
    await hooks.refetch();
    if (hooks.error) throw hooks.error;
    notice = '';
  }
  async function submitHook(e: SubmitEvent) {
    e.preventDefault();
    if (!canAdmin) return;
    await action.run(async () => {
      if (createWebhook)
        await createWebhook({
          projectId,
          segmentId: hookSegment,
          name: hookName,
          kind: hookKind,
          url: hookUrl,
          signingSecret: signing,
        });
      else
        dataOrThrow(
          await saveHook.execute({
            projectId,
            input: {
              segmentId: hookSegment,
              name: hookName,
              kind: hookKind,
              enabled: true,
              config: { url: hookUrl, signing_ref: signing },
            },
          }),
        );
      signing = '';
      hookName = '';
      hookUrl = '';
      await reload();
    });
  }
  async function deleteHook(id: string) {
    if (!canAdmin) return;
    await action.run(async () => {
      dataOrThrow(await removeHook.execute({ projectId, id }));
      await reload();
    });
  }
  async function retry(id: string) {
    if (!canAdmin) return;
    await action.run(async () => {
      const result = dataOrThrow<ReplayWebhookMutation>(await replay.execute({ projectId, id }));
      if (!result.replayWebhook)
        throw new Error('Enable the segment and webhook before replaying.');
      await reload();
    });
  }
</script>

{#if notice}<p role="alert" class="cm-error">{notice}</p>{/if}
<Panel
  title="Webhooks and Zapier"
  note="Send each segment entry to a receiver or a Zapier Catch Hook."
>
  {#if hooks.error}<p role="alert" class="cm-error cm:mx-5 cm:mb-4">
      {errorMessage(hooks.error)}
    </p>{/if}
  {#if webhooks.length}<ul class="cm:border-t cm:border-line">
      {#each webhooks as hook (hook.id)}<li
          class="cm:flex cm:items-center cm:justify-between cm:gap-3 cm:border-b cm:border-line cm:px-5 cm:py-2"
        >
          <span>{hook.name} · {hook.kind} · {hook.enabled ? 'Active' : 'Paused'}</span><Button
            variant="danger-ghost"
            size="sm"
            disabled={action.busy}
            onclick={() => deleteHook(hook.id)}>Remove</Button
          >
        </li>{/each}
    </ul>{/if}
  {#if segments.length}
    <form onsubmit={submitHook} class="cm-panel-body {webhooks.length ? 'cm:pt-4' : ''}">
      <fieldset disabled={action.busy} class="cm:grid cm:gap-4 cm:sm:grid-cols-2">
        <label
          >Segment<select bind:value={hookSegment} required
            ><option value="">Select a segment</option
            >{#each segments as segment (segment.id)}<option value={segment.id}
                >{segment.name}</option
              >{/each}</select
          ></label
        >
        <label>Webhook name<input bind:value={hookName} required maxlength="100" /></label>
        <label
          >Receiver<select bind:value={hookKind}
            ><option value="webhook">Webhook</option><option value="zapier"
              >Zapier Catch Hook</option
            ></select
          ></label
        >
        <label
          >Endpoint URL<input
            type="url"
            bind:value={hookUrl}
            required
            placeholder="https://…"
          /></label
        >
        <div class="cm:grid cm:gap-1.5 cm:sm:col-span-2">
          <label
            >{createWebhook ? 'Signing secret' : 'Signing secret environment reference'}<input
              type={createWebhook ? 'password' : 'text'}
              bind:value={signing}
              required
              minlength={createWebhook ? 16 : 1}
              autocomplete="off"
              aria-describedby="{uid}-signing"
              placeholder={createWebhook
                ? 'At least 16 bytes'
                : `CLICKMAN_${projectId.replaceAll('-', '').toUpperCase()}_WEBHOOK_SIGNING`}
            /></label
          >
          <p id="{uid}-signing" class="cm:text-xs cm:text-muted">
            {createWebhook
              ? 'Receivers get a stable X-Clickman-Event-Id and an HMAC signature. Delivery is at least once; use the event ID to deduplicate.'
              : 'Receivers get a stable X-Clickman-Event-Id and an HMAC signature. Delivery is at least once; use the event ID to deduplicate. Set the referenced secret on your worker.'}
          </p>
        </div>
        <div><Button type="submit">Add webhook</Button></div>
      </fieldset>
    </form>
  {:else}<p class="cm-panel-body cm:text-muted">
      Create a segment first: a webhook fires when someone enters it.
    </p>{/if}
</Panel>
{#if webhooks.length || logs.length}<Panel title="Delivery log">
    <div class="cm-flush">
      <table>
        <thead
          ><tr
            ><th>Event</th><th>Status</th><th class="cm:text-right">Attempts</th><th>Response</th
            ><th><span class="cm:sr-only">Actions</span></th></tr
          ></thead
        ><tbody
          >{#each logs as log (log.id)}<tr
              ><td class="cm:font-mono cm:text-xs">{log.entryId}</td><td>{log.status}</td><td
                class="cm:text-right">{log.attempts}</td
              ><td
                >{log.lastStatus ?? '—'}{#if log.lastError}<span
                    class="cm:block cm:text-xs cm:text-muted">{log.lastError}</span
                  >{/if}</td
              ><td class="cm:text-right"
                ><Button
                  variant="ghost"
                  size="sm"
                  disabled={action.busy || log.status === 'canceled'}
                  onclick={() => retry(log.id)}>Replay</Button
                ></td
              ></tr
            >{:else}<tr
              ><td colspan="5" class="cm:py-6 cm:text-center cm:text-muted"
                >No delivery attempts yet.</td
              ></tr
            >{/each}</tbody
        >
      </table>
    </div>
  </Panel>{/if}
