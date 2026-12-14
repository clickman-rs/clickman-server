<script lang="ts">
  import { untrack } from 'svelte';
  import { createMutation } from 'cachebay/svelte';
  import {
    SaveMessageTemplateDocument,
    SendTestMessageTemplateDocument,
  } from '../graphql/generated';
  import { dataOrThrow } from '../graphql/errors';
  import Button from '../ui/Button.svelte';
  import EditorDialog from '../ui/EditorDialog.svelte';
  import { createAction } from '../ui/action.svelte';
  import type { Template, Workspace } from './types';
  import { variables, sampleFor, templateTriggers, fromText, fields } from './template';
  import CodeField from './CodeField.svelte';
  import TemplatePreview from './TemplatePreview.svelte';
  import Variables from './Variables.svelte';
  let {
    projectId,
    workspace,
    initial,
    channel,
    trigger,
    onsaved,
    oncancel,
    busy = $bindable(false),
  }: {
    projectId: string;
    workspace: Workspace;
    initial?: Workspace['templates'][number];
    channel?: Template['type'];
    trigger?: string;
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
  const triggers = $derived(
    trigger !== undefined ? [trigger] : templateTriggers(workspace, initial?.key),
  );
  let segmentExample = $state(false);
  const segment = $derived(
    triggers.length ? triggers.every((t) => t.startsWith('segment:')) : segmentExample,
  );
  const available = $derived(sampleFor(workspace, draft.type, segment));
  const example = $derived(JSON.stringify(available, null, 2));
  let sample = $state(untrack(() => example));
  let asText = $state(false);
  let target: HTMLInputElement | HTMLTextAreaElement | undefined;
  let plain: HTMLTextAreaElement;
  const focus = (el: typeof target) => (target = el);
  function insert(text: string) {
    const field = target?.isConnected ? target : plain;
    field.setRangeText(
      text,
      field.selectionStart ?? field.value.length,
      field.selectionEnd ?? field.value.length,
      'end',
    );
    field.dispatchEvent(new Event('input', { bubbles: true }));
    field.focus();
  }
  const warning = $derived.by(() => {
    if (!triggers.length) return '';
    const names = new Set(fields(available).map((f) => f.name));
    const missing = new Set<string>();
    for (const value of [draft.title, draft.subject, draft.text, draft.html, draft.button?.label]) {
      if (!value) continue;
      for (const match of value.matchAll(/{{-?\s*([\w.]+)\s*(?:\||-?}})/g))
        if (!names.has(match[1]) && !/^(?:true|false|nil|null|\d+)$/.test(match[1]))
          missing.add(match[1]);
    }
    return missing.size ? 'Unavailable for this trigger: ' + [...missing].join(', ') : '';
  });
  function switchChannel(type: Template['type']) {
    const defaults = sample === example;
    const { text, html } = draft;
    draft =
      type === 'email'
        ? { type, from: '', reply_to: '', subject: '', text, html }
        : { type, presentation: 'modal', text, html };
    asText = false;
    if (defaults) sample = example;
  }
  function buttonAction(value: string) {
    draft.button = value
      ? {
          action: value,
          label:
            draft.button?.label ?? (value === 'open_project' ? 'Open project' : 'Open handbook'),
        }
      : undefined;
  }
  const action = createAction((v) => (busy = v));
  const save = createMutation({ query: SaveMessageTemplateDocument });
  const test = createMutation({ query: SendTestMessageTemplateDocument });
  const send = createAction((v) => (busy = v));
  let testing = $state(false),
    email = $state(''),
    status = $state('');
  $effect(() => {
    const storageKey = 'clickman:test-recipient:' + projectId;
    try {
      email = localStorage.getItem(storageKey) ?? '';
    } catch {
      email = '';
    }
    status = '';
  });
  function sendTest(e: SubmitEvent) {
    e.preventDefault();
    return send.run(async () => {
      status = '';
      const id = projectId,
        address = email.trim();
      if (!address) throw Error('Enter a test email address.');
      const definition = $state.snapshot(draft);
      dataOrThrow(
        await test.execute({ id, definition, email: address, variables: variables(sample) }),
      );
      status =
        definition.type === 'email'
          ? 'Email accepted by the provider.'
          : 'In-app message queued for this account.';
      try {
        localStorage.setItem('clickman:test-recipient:' + id, address);
      } catch {
        /* Storage is optional. */
      }
      testing = false;
    });
  }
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
          variables: variables(sample),
        }),
      );
      await onsaved(key);
    });
  }
</script>

<form onsubmit={submit} class="cm-template" oninput={() => (status = '')}>
  <header class="cm-titlebar">
    <div class="cm-buttons">
      <h1>{initial ? initial.key : 'New template'}</h1>
      {#if channel || initial}<span class="cm-state"
          >{draft.type === 'email' ? 'Email' : 'In-app'}</span
        >{/if}
      {#if initial}<span class="cm-note">Version {initial.version}</span>{/if}
    </div>
    <div class="cm-buttons">
      <Button variant="ghost" disabled={busy} onclick={oncancel}>Cancel</Button>
      <Button
        variant="secondary"
        disabled={busy}
        onclick={() => {
          testing = true;
          status = '';
        }}>Send test</Button
      >
      <Button type="submit" disabled={busy}>Save template</Button>
    </div>
  </header>
  {#if action.error}<p role="alert" class="cm-error">{action.error}</p>{/if}
  {#if status}<p role="status" class="cm-note">{status}</p>{/if}
  <div class="cm-template-grid">
    <fieldset class="cm-fields" disabled={busy}>
      <div class="cm-template-row">
        <h2>Message</h2>
        {#if draft.type === 'in_app'}
          <div class="cm-toggle" role="group" aria-label="Presentation">
            {#each ['modal', 'notification'] as mode}
              <Button
                variant="toggle"
                size="sm"
                aria-pressed={(draft.presentation ?? 'notification') === mode}
                onclick={() => (draft.presentation = mode === 'modal' ? 'modal' : 'notification')}
                >{mode === 'modal' ? 'Modal' : 'Notification'}</Button
              >
            {/each}
          </div>
        {/if}
      </div>
      {#if !initial}<div class:cm-field-pair={!channel}>
          <label
            >Template key<input
              bind:value={key}
              required
              maxlength="100"
              pattern="[a-zA-Z0-9_.\-]+"
            /></label
          >
          {#if !channel}<label
              >Channel<select
                value={draft.type}
                onchange={(e) => switchChannel(e.currentTarget.value as Template['type'])}
              >
                <option value="in_app">In-app</option><option value="email">Email</option>
              </select></label
            >{/if}
        </div>{/if}
      {#if draft.type === 'email'}
        <label
          >Email stream<select bind:value={draft.stream} required>
            <option value={undefined}>Choose a project stream</option>
            {#each workspace.email?.streams ?? [] as s}<option value={s.key}>{s.name}</option
              >{/each}
          </select></label
        >
        <div class="cm-field-pair">
          <label>From<input type="email" required bind:value={draft.from} /></label>
          <label>Reply-To<input type="email" required bind:value={draft.reply_to} /></label>
        </div>
        <label
          >Subject<input
            required
            bind:value={draft.subject}
            onfocus={(e) => focus(e.currentTarget)}
          /></label
        >
      {:else}
        <label
          >Title (optional)<input
            bind:value={draft.title}
            onfocus={(e) => focus(e.currentTarget)}
          /></label
        >
      {/if}
      <label
        ><span
          >Plain text <span class="cm-note"
            >{draft.html?.trim() ? 'Required fallback' : 'Required'}</span
          ></span
        >
        <textarea
          aria-label="Plain text"
          rows="5"
          required
          bind:this={plain}
          bind:value={draft.text}
          oninput={() => (asText = !!draft.html?.trim())}
          onfocus={(e) => focus(e.currentTarget)}></textarea>
      </label>
      <div class="cm-html-field">
        <div class="cm-template-row">
          <span>HTML <span class="cm-note">Optional</span></span>
          {#if !draft.html?.trim() && draft.text.trim()}<button
              type="button"
              class="cm-resource-link"
              onclick={() => {
                draft.html = fromText(draft.text);
                asText = false;
              }}>Create from text</button
            >{/if}
        </div>
        <CodeField
          label="HTML (optional)"
          language="html"
          bind:value={draft.html}
          placeholder="<p>Your message here</p>"
          onfocus={focus}
          onedit={() => (asText = false)}
        />
        <p class="cm-note">
          {draft.type === 'email'
            ? 'Plain text is available to email clients that do not display HTML.'
            : 'The app uses HTML first. Plain text is the fallback and supports screen readers.'}
        </p>
      </div>
      {#if draft.type === 'in_app'}
        <div class:cm-field-pair={!!draft.button}>
          <label
            >Button action<select
              value={draft.button?.action ?? ''}
              onchange={(e) => buttonAction(e.currentTarget.value)}
            >
              <option value="">None</option><option value="open_project">Open project</option
              ><option value="open_handbook">Open handbook</option>
            </select></label
          >
          {#if draft.button}<label
              >Button label<input
                required
                bind:value={draft.button.label}
                onfocus={(e) => focus(e.currentTarget)}
              /></label
            >{/if}
        </div>
      {/if}
    </fieldset>
    <section class="cm-fields cm-template-preview" aria-label="Message preview">
      <TemplatePreview {projectId} {draft} {sample} bind:asText />
      {#if !triggers.length && workspace.segment_samples && JSON.stringify(workspace.samples?.[draft.type]) !== JSON.stringify(workspace.segment_samples[draft.type])}
        <label class="cm-context"
          >Sample trigger
          <select
            disabled={busy}
            value={segmentExample ? 'segment' : 'event'}
            onchange={(e) => {
              const defaults = sample === example;
              segmentExample = e.currentTarget.value === 'segment';
              if (defaults) sample = example;
            }}
            ><option value="event">Event</option><option value="segment">Segment entry</option
            ></select
          >
        </label>
      {/if}
      <Variables
        bind:sample
        {available}
        {insert}
        disabled={busy}
        context={segment ? 'Segment entry' : 'Event'}
        {warning}
      />
    </section>
  </div>
</form>
{#if testing}
  <EditorDialog label="Send test" busy={send.busy} oncancel={() => (testing = false)}>
    <form onsubmit={sendTest} class="cm-fields cm-send">
      <label
        >Test recipient email<input
          type="text"
          inputmode="email"
          autocomplete="off"
          required
          bind:value={email}
          disabled={send.busy}
        /></label
      >
      {#if draft.type === 'in_app'}<p class="cm-note">
          Use the email of an account in this project. The test appears in the app.
        </p>{/if}
      {#if send.error}<p class="cm-error" role="alert">{send.error}</p>{/if}
      <div class="cm-buttons cm:justify-end">
        <Button variant="ghost" disabled={send.busy} onclick={() => (testing = false)}
          >Cancel</Button
        >
        <Button type="submit" disabled={send.busy}>{send.busy ? 'Sending…' : 'Send test'}</Button>
      </div>
    </form>
  </EditorDialog>
{/if}
