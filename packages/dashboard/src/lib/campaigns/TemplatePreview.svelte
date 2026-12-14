<script lang="ts">
  import { getContext } from 'svelte';
  import { createMutation } from 'cachebay/svelte';
  import {
    PreviewMessageTemplateDocument,
    type PreviewMessageTemplateMutation,
  } from '../graphql/generated';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import type { ClickmanWorkspaceProps } from '../types';
  import type { Template } from './types';
  import { previewKey, frame, variables } from './template';
  import InAppPreview from './InAppPreview.svelte';
  import Button from '../ui/Button.svelte';

  let {
    projectId,
    draft,
    sample,
    asText = $bindable(false),
  }: {
    projectId: string;
    draft: Template;
    sample: string;
    asText: boolean;
  } = $props();
  const readPreview = getContext<() => ClickmanWorkspaceProps['inAppPreview']>(previewKey);
  const AppPreview = $derived(readPreview?.() ?? InAppPreview);
  const render = createMutation({ query: PreviewMessageTemplateDocument });
  let message = $state.raw<Template>();
  let error = $state('');
  let waiting = $state(false);
  let mobile = $state(false);
  const email = $derived(draft.type === 'email');
  const rich = $derived(!!message?.html?.trim() && !asText);
  const hasHtml = $derived(!!draft.html?.trim());
  $effect(() => {
    const definition: Template = JSON.parse(JSON.stringify(draft));
    const id = projectId,
      source = sample;
    let active = true;
    error = '';
    waiting = false;
    let values;
    try {
      values = variables(source);
    } catch (e) {
      error = errorMessage(e);
      return;
    }
    if (
      !Object.values({ ...definition, label: definition.button?.label }).some(
        (v) => typeof v === 'string' && (v.includes('{{') || v.includes('{%')),
      )
    ) {
      message = definition;
      return;
    }
    waiting = true;
    const timer = setTimeout(async () => {
      try {
        const response = dataOrThrow<PreviewMessageTemplateMutation>(
          await render.execute({ id, definition, variables: values }),
        );
        if (active) message = { ...definition, ...(response.previewMessageTemplate as Template) };
      } catch (e) {
        if (active) error = errorMessage(e);
      } finally {
        if (active) waiting = false;
      }
    }, 300);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });
</script>

<header class="cm-template-row">
  <div class="cm-buttons">
    <h2>Preview</h2>
    <span class="cm-live" class:pending={waiting || !!error}
      >{error ? 'Check draft' : waiting ? 'Updating…' : 'Live'}</span
    >
  </div>
  <div class="cm-buttons">
    {#if email}<div class="cm-toggle">
        <Button variant="toggle" size="sm" aria-pressed={!mobile} onclick={() => (mobile = false)}
          >Desktop</Button
        ><Button variant="toggle" size="sm" aria-pressed={mobile} onclick={() => (mobile = true)}
          >Mobile</Button
        >
      </div>{/if}
    <div class="cm-toggle">
      <Button variant="toggle" size="sm" aria-pressed={!asText} onclick={() => (asText = false)}
        >{email ? 'HTML' : 'In app'}</Button
      >
      <Button
        variant="toggle"
        size="sm"
        disabled={!hasHtml}
        aria-pressed={asText}
        onclick={() => (asText = true)}>Plain text</Button
      >
    </div>
  </div>
</header>
{#if error}<p class="cm-error" role="alert">
    {error}{message ? ' Showing the last valid preview.' : ''}
  </p>{/if}
{#snippet body(theme: 'dark' | 'light' = 'light')}
  {#if rich}<iframe
      class="cm-template-frame"
      title={email ? 'HTML email preview' : 'HTML in-app preview'}
      sandbox=""
      referrerpolicy="no-referrer"
      tabindex="-1"
      srcdoc={frame(message?.html ?? '', theme)}
    ></iframe>
  {:else}<p class="cm-message-text">{message?.text || 'Your message will appear here.'}</p>{/if}
{/snippet}
{#if message && message.type === draft.type}
  {#if email}
    <div class="cm-email-stage">
      <div class="cm-email-card" class:mobile>
        <strong>{message.subject || 'Subject'}</strong>
        <div class="cm-note">
          From {message.from || '—'}<br />Reply-To {message.reply_to || '—'}
        </div>
        {@render body()}
      </div>
    </div>
  {:else}
    <AppPreview
      title={message.title ?? undefined}
      presentation={message.presentation ?? 'notification'}
      button={message.button ?? undefined}
      html={rich}
      {body}
    />
  {/if}
  <div class="cm-template-row cm-note">
    <span
      >{rich
        ? 'Showing HTML'
        : asText && hasHtml
          ? 'Plain text fallback · HTML is primary'
          : 'Showing plain text'}</span
    >
    <span
      >{email
        ? mobile
          ? 'Mobile'
          : 'Desktop'
        : message.presentation === 'modal'
          ? 'Modal'
          : 'Notification'}</span
    >
  </div>
{:else}<div class="cm-preview-stage"><p class="cm-note">Waiting for a valid message</p></div>{/if}
