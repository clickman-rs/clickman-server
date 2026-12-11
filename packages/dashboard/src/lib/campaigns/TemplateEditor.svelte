<script lang="ts">
  import { untrack } from 'svelte';
  import { createMutation } from 'cachebay/svelte';
  import {
    SaveMessageTemplateDocument,
    SendTestMessageTemplateDocument,
    PreviewMessageTemplateDocument,
    type PreviewMessageTemplateMutation,
  } from '../graphql/generated';
  import { dataOrThrow } from '../graphql/errors';
  import Button from '../ui/Button.svelte';
  import { createAction } from '../ui/action.svelte';
  import type { Template, Workspace } from './types';
  let {
    projectId,
    workspace,
    initial,
    channel,
    onsaved,
    oncancel,
    busy = $bindable(false),
  }: {
    projectId: string;
    workspace: Workspace;
    initial?: Workspace['templates'][number];
    channel?: Template['type'];
    onsaved: (key: string) => Promise<void>;
    oncancel: () => void;
    busy?: boolean;
  } = $props();
  let key = $state(untrack(() => initial?.key ?? ''));
  let draft = $state<Template>(
    untrack(() =>
      initial
        ? JSON.parse(JSON.stringify(initial.definition))
        : channel === 'email'
          ? { type: 'email', text: '' }
          : { type: 'in_app', presentation: 'modal', text: '' },
    ),
  );
  function sampleFor(type: Template['type']) {
    return JSON.stringify(workspace.samples?.[type] ?? workspace.sample, null, 2);
  }
  let sample = $state(untrack(() => sampleFor(draft.type)));
  let preview = $state<Template | null>(null);
  let format = $state<'html' | 'text'>('html');
  // Render operator HTML in an opaque, network-isolated frame. Mail links stay inert in the editor.
  const previewHeader = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'none'; base-uri 'none'"><style>body{font:14px/1.5 system-ui;margin:12px;color:#172324;overflow-wrap:anywhere}a{pointer-events:none}</style>`;

  const test = createMutation({ query: SendTestMessageTemplateDocument });
  let email = $state('');
  let status = $state('');
  $effect(() => {
    const storageKey = 'clickman:test-recipient:' + projectId;
    try {
      email = localStorage.getItem(storageKey) ?? '';
    } catch {
      email = '';
    }
    status = '';
  });
  function clearPreview() {
    preview = null;
    status = '';
  }
  function variables() {
    const data = JSON.parse(sample);
    if (!data || typeof data !== 'object' || Array.isArray(data))
      throw Error('Liquid variables must be a JSON object.');
    return data;
  }
  function sendTest() {
    return action.run(async () => {
      status = '';
      const destinationProject = projectId;
      const definition = $state.snapshot(draft);
      const address = email.trim();
      if (!address) throw Error('Enter a test email address.');
      dataOrThrow(
        await test.execute({
          id: destinationProject,
          definition,
          email: address,
          variables: variables(),
        }),
      );
      status =
        definition.type === 'email'
          ? 'Email accepted by the provider.'
          : 'In-app message queued for this account.';
      try {
        localStorage.setItem('clickman:test-recipient:' + destinationProject, address);
      } catch {
        /* Sending also works with browser storage disabled. */
      }
    });
  }
  const action = createAction((value) => (busy = value));
  const save = createMutation({ query: SaveMessageTemplateDocument });
  const render = createMutation({ query: PreviewMessageTemplateDocument });
  function submit(e: SubmitEvent) {
    e.preventDefault();
    return action.run(async () => {
      if (!initial && workspace.templates.some((t) => t.key === key))
        throw Error('A template already uses this key.');
      dataOrThrow(
        await save.execute({
          id: projectId,
          key,
          definition: $state.snapshot(draft),
          variables: variables(),
        }),
      );
      await onsaved(key);
    });
  }
  function showPreview() {
    return action.run(async () => {
      preview = dataOrThrow<PreviewMessageTemplateMutation>(
        await render.execute({
          id: projectId,
          definition: $state.snapshot(draft),
          variables: variables(),
        }),
      ).previewMessageTemplate as Template;
    });
  }
</script>

<form onsubmit={submit} class="cm-document">
  <div class="cm-titlebar">
    <div>
      <h1>{initial ? initial.key : 'New template'}</h1>
      {#if initial}<p class="cm-note">Version {initial.version}</p>{/if}
    </div>
    <div class="cm-buttons">
      <Button variant="secondary" disabled={action.busy} onclick={oncancel}>Cancel</Button><Button
        type="submit"
        disabled={action.busy}>Save template</Button
      >
    </div>
  </div>
  {#if action.error}<p role="alert" class="cm-error">{action.error}</p>{/if}
  <div class="cm-editor-columns">
    <section class="cm-surface">
      <header class="cm-panel-head"><h2>Message</h2></header>
      <fieldset disabled={action.busy} class="cm-panel-body cm-fields" oninput={clearPreview}>
        <div class="cm-field-pair">
          <label
            >Template key<input
              bind:value={key}
              required
              disabled={!!initial}
              maxlength="100"
              pattern="[a-zA-Z0-9_.\-]+"
            /></label
          >
          <label
            >Channel<select
              value={draft.type}
              disabled={!!channel || !!initial}
              onchange={(e) => {
                const useDefaultSample = sample === sampleFor(draft.type);
                draft =
                  e.currentTarget.value === 'email'
                    ? { type: 'email', from: '', reply_to: '', subject: '', text: draft.text }
                    : { type: 'in_app', presentation: 'modal', text: draft.text };
                if (useDefaultSample) sample = sampleFor(draft.type);
                preview = null;
              }}
            >
              <option value="in_app">In-app</option><option value="email">Email</option>
            </select></label
          >
        </div>
        {#if draft.type === 'email'}
          <label
            >Email stream<select bind:value={draft.stream} required>
              <option value={undefined}>Choose a project stream</option>
              {#each workspace.email?.streams ?? [] as stream}<option value={stream.key}
                  >{stream.name} · {stream.class}</option
                >{/each}
            </select></label
          >
          <div class="cm-field-pair">
            <label>From<input type="email" required bind:value={draft.from} /></label>
            <label>Reply-To<input type="email" required bind:value={draft.reply_to} /></label>
          </div>
          <label>Subject<input required bind:value={draft.subject} /></label>
        {:else}
          <label
            >Presentation<select
              value={draft.presentation ?? 'notification'}
              onchange={(e) =>
                (draft.presentation = e.currentTarget.value as Template['presentation'])}
            >
              <option value="modal">Modal</option><option value="notification">Notification</option>
            </select></label
          >
          <label>Title (optional)<input bind:value={draft.title} /></label>
        {/if}
        <label>Plain text<textarea rows="5" required bind:value={draft.text}></textarea></label>
        <details class="cm-disclosure" open={!!initial?.definition.html}>
          <summary>HTML version</summary>
          <label>HTML (optional)<textarea rows="6" bind:value={draft.html}></textarea></label>
        </details>
        {#if draft.type === 'in_app'}<label
            >Button action<select
              value={draft.button?.action ?? ''}
              onchange={(e) => {
                draft.button = e.currentTarget.value
                  ? { action: e.currentTarget.value, label: draft.button?.label ?? '' }
                  : undefined;
                preview = null;
              }}
            >
              <option value="">None</option><option value="open_project">Open project</option
              ><option value="open_handbook">Open handbook</option>
            </select></label
          >{#if draft.button}<label
              >Button label<input required bind:value={draft.button.label} /></label
            >{/if}{/if}
      </fieldset>
    </section>
    <section class="cm-surface cm-preview" aria-label="Message preview">
      <header class="cm-panel-head">
        <h2>Preview</h2>
        <Button variant="secondary" size="sm" disabled={action.busy} onclick={showPreview}
          >Preview message</Button
        >
      </header>
      <div class="cm-panel-body cm-fields">
        {#if preview}
          <article class="cm-message">
            <strong>{preview.subject || preview.title || 'In-app message'}</strong>
            {#if preview.from}<p class="cm-note">
                From {preview.from}<br />Reply to {preview.reply_to}
              </p>{/if}
            {#if preview.html}
              <div class="cm-buttons" aria-label="Preview format">
                <Button
                  size="sm"
                  variant={format === 'html' ? 'secondary' : 'ghost'}
                  aria-pressed={format === 'html'}
                  onclick={() => (format = 'html')}>HTML</Button
                >
                <Button
                  size="sm"
                  variant={format === 'text' ? 'secondary' : 'ghost'}
                  aria-pressed={format === 'text'}
                  onclick={() => (format = 'text')}>Plain text</Button
                >
              </div>
            {/if}
            {#if preview.html && format === 'html'}<iframe
                title={draft.type === 'email' ? 'HTML email preview' : 'HTML in-app preview'}
                sandbox=""
                referrerpolicy="no-referrer"
                srcdoc={previewHeader + preview.html}
                class="cm-mail-frame"
              ></iframe>
            {:else}<p class="cm-message-text">{preview.text}</p>{/if}
            {#if preview.button}<span class="cm-state">{preview.button.label}</span>{/if}
          </article>
        {:else}<p class="cm-note">Preview this message with sample recipient data.</p>{/if}
        <details class="cm-disclosure">
          <summary>Liquid variables</summary>
          <label
            >Preview variables<textarea
              rows="8"
              bind:value={sample}
              oninput={clearPreview}
              disabled={action.busy}></textarea></label
          >
        </details>
        <label
          >Test recipient email<input
            type="text"
            inputmode="email"
            autocomplete="off"
            bind:value={email}
            oninput={() => (status = '')}
            onkeydown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                void sendTest();
              }
            }}
            disabled={action.busy}
          /></label
        >
        {#if draft.type === 'in_app'}<p class="cm-note">
            Use the email of an account in this project.
          </p>{/if}
        <div>
          <Button variant="secondary" disabled={action.busy} onclick={sendTest}>Send test</Button>
        </div>
        {#if status}<p role="status">{status}</p>{/if}
      </div>
    </section>
  </div>
</form>
