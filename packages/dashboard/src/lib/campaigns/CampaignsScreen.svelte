<script lang="ts">
  import { onDestroy } from 'svelte';
  import { createQuery, createMutation } from 'cachebay/svelte';
  import {
    CampaignWorkspaceDocument,
    CampaignStateDocument,
    type CampaignWorkspaceQuery,
  } from '../graphql/generated';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import { getEventChoices } from '../events/options';
  import type { Workspace, Campaign } from './types';
  import type { EditorRoute, OpenEditor } from '../types';
  import Button from '../ui/Button.svelte';
  import { createAction } from '../ui/action.svelte';
  import CampaignEditor from './CampaignEditor.svelte';
  import CampaignHistory from './CampaignHistory.svelte';
  import TemplateEditor from './TemplateEditor.svelte';

  let {
    projectId,
    section,
    editor,
    openEditor,
    funnels,
    onfunnelschanged,
  }: {
    projectId: string;
    section: 'campaigns' | 'templates';
    editor?: EditorRoute;
    openEditor: OpenEditor;
    funnels: { key: string; name: string }[];
    onfunnelschanged: () => Promise<void>;
  } = $props();
  const query = createQuery<CampaignWorkspaceQuery>({
    query: CampaignWorkspaceDocument,
    variables: () => ({ id: projectId }),
  });
  const readEvents = getEventChoices();
  const change = createMutation({ query: CampaignStateDocument }),
    action = createAction();
  const workspace = $derived(query.data?.project.campaignWorkspace as Workspace | undefined);
  const events = $derived(readEvents());
  const segments = $derived(
    (query.data?.project.segments ?? []).map((s) => ({ key: 'segment:' + s.id, name: s.name })),
  );
  const id = $derived(typeof editor === 'object' ? editor.id : undefined);
  const campaign = $derived(workspace?.campaigns.find((c) => c.id === id)),
    template = $derived(workspace?.templates.find((t) => t.key === id));
  let activity = $state(false);
  const templates = $derived(section === 'templates');
  const title = $derived(templates ? 'Templates' : 'Campaigns');
  async function refresh() {
    await query.refetch();
    if (query.error) throw query.error;
  }
  let mounted = true;
  onDestroy(() => {
    mounted = false;
  });
  async function finish() {
    if (!mounted) return;
    await refresh();
    if (mounted) openEditor();
  }
  function changeState(c: Campaign, state: string) {
    return action.run(async () => {
      dataOrThrow(await change.execute({ id: projectId, campaign: c.id, state }));
      await refresh();
    });
  }
</script>

{#if query.error || action.error}<p role="alert" class="cm-error">
    {action.error || errorMessage(query.error)}
  </p>{/if}
{#if !workspace}
  {#if !query.error}<p class="cm-empty" role="status">Loading {section}…</p>{/if}
{:else if editor}
  <div class="cm-back">
    <Button size="sm" variant="ghost" onclick={() => openEditor()}>← {title}</Button>
  </div>
  {#if editor !== 'new' && (templates ? !template : !campaign)}<p class="cm-empty">
      This {templates ? 'template' : 'campaign'} could not be found.
    </p>
  {:else if templates}
    {#key id}<TemplateEditor
        {projectId}
        {workspace}
        initial={template}
        onsaved={finish}
        oncancel={() => openEditor()}
      />{/key}
  {:else}
    {#if campaign}<div class="cm-view-switch" aria-label="Campaign view">
        <Button
          size="sm"
          variant={!activity ? 'secondary' : 'ghost'}
          aria-pressed={!activity}
          onclick={() => (activity = false)}>Workflow</Button
        >
        <Button
          size="sm"
          variant={activity ? 'secondary' : 'ghost'}
          aria-pressed={activity}
          onclick={() => (activity = true)}>Activity</Button
        >
      </div>{/if}
    <div hidden={activity && !!campaign}>
      <CampaignEditor
        {projectId}
        {workspace}
        initial={campaign}
        {events}
        {segments}
        {funnels}
        {onfunnelschanged}
        onrefresh={refresh}
        onsaved={finish}
        oncancel={() => openEditor()}
      />
    </div>
    {#if activity && campaign}<div class="cm-titlebar"><h1>{campaign.name}</h1></div>
      <CampaignHistory {projectId} campaignId={campaign.id} />{/if}
  {/if}
{:else}
  <div class="cm-document">
    <header class="cm-titlebar">
      <div>
        <h1>{title}</h1>
        <p class="cm-note">
          {templates
            ? 'Reusable email and in-app messages.'
            : 'Manage enrollment, steps and delivery.'}
        </p>
      </div>
      <Button onclick={() => openEditor('new')}
        >+ {templates ? 'Create template' : 'Create campaign'}</Button
      >
    </header>
    <section class="cm-surface cm-index" aria-label={title}>
      {#if templates}
        {#if workspace.templates.length}<div class="cm-flush">
            <table>
              <thead><tr><th>Template</th><th>Channel</th><th>Version</th></tr></thead><tbody>
                {#each workspace.templates as t (t.key)}<tr
                    ><td
                      ><button
                        type="button"
                        class="cm-resource-link"
                        onclick={() => openEditor({ id: t.key })}>{t.key}</button
                      ></td
                    >
                    <td>{t.definition.type === 'email' ? 'Email' : 'In-app'}</td><td
                      >v{t.version}</td
                    ></tr
                  >{/each}
              </tbody>
            </table>
          </div>{:else}<p class="cm-empty">
            No templates yet. Create a message to use in a campaign.
          </p>{/if}
      {:else if workspace.campaigns.length}
        <div class="cm-flush">
          <table>
            <thead
              ><tr
                ><th>Campaign</th><th>Status</th><th>Participants</th><th>Steps</th><th
                  ><span class="cm:sr-only">Enrollment controls</span></th
                ></tr
              ></thead
            ><tbody>
              {#each workspace.campaigns as c (c.id)}<tr
                  ><td
                    ><button
                      type="button"
                      class="cm-resource-link"
                      onclick={() => openEditor({ id: c.id })}>{c.name}</button
                    ></td
                  >
                  <td><span class="cm-state" class:live={c.state === 'active'}>{c.state}</span></td
                  ><td>{c.occupied}/{c.maximum ?? '∞'}</td><td>{c.steps.length}</td>
                  <td
                    ><div class="cm-buttons">
                      {#if c.state === 'active'}<Button
                          size="sm"
                          variant="ghost"
                          disabled={action.busy}
                          onclick={() => changeState(c, 'paused')}>Pause</Button
                        >
                      {:else}<Button
                          size="sm"
                          variant="ghost"
                          disabled={action.busy}
                          onclick={() => changeState(c, 'active')}
                          >{c.state === 'paused' ? 'Resume' : 'Activate'}</Button
                        >{/if}
                      {#if c.state !== 'draft' && c.state !== 'closed'}<Button
                          size="sm"
                          variant="ghost"
                          disabled={action.busy}
                          onclick={() => changeState(c, 'closed')}>Close enrollment</Button
                        >{/if}
                    </div></td
                  >
                </tr>{/each}
            </tbody>
          </table>
        </div>
      {:else}<p class="cm-empty">
          No campaigns yet. Choose an enrollment trigger to start your first workflow.
        </p>{/if}
    </section>
  </div>
{/if}
