<script lang="ts">
  import { untrack, tick } from 'svelte';
  import { createMutation } from 'cachebay/svelte';
  import { SaveCampaignDocument } from '../graphql/generated';
  import { dataOrThrow } from '../graphql/errors';
  import Button from '../ui/Button.svelte';
  import EditorDialog from '../ui/EditorDialog.svelte';
  import StepActions from './StepActions.svelte';
  import { createAction } from '../ui/action.svelte';
  import type { Choice } from '../ui/choices';
  import SegmentForm from '../segments/SegmentForm.svelte';
  import TemplateEditor from './TemplateEditor.svelte';
  import TriggerField from './TriggerField.svelte';
  import DelayField from './DelayField.svelte';
  import {
    newStep,
    type Campaign,
    type Workspace,
    type StepAction,
    type Template,
    type Step,
  } from './types';
  import {
    actionTitle,
    creditMaximum,
    draftCampaign,
    stepTitle,
    timing,
    triggerName,
  } from './workflow';

  let {
    projectId,
    workspace,
    initial,
    events,
    segments,
    funnels,
    onrefresh,
    onfunnelschanged,
    onsaved,
    oncancel,
  }: {
    projectId: string;
    workspace: Workspace;
    initial?: Campaign;
    events: Choice[];
    segments: Choice[];
    funnels: { key: string; name: string }[];
    onrefresh: () => Promise<void>;
    onfunnelschanged: () => Promise<void>;
    onsaved: () => Promise<void>;
    oncancel: () => void;
  } = $props();
  let draft = $state(untrack(() => draftCampaign(initial, workspace.templates)));
  let selected = $state(-1),
    modal = $state<'template' | 'segment' | null>(null),
    modalBusy = $state(false);
  let keyOverride = $state(untrack(() => !!initial));
  const current = $derived(draft.steps[selected]);
  let templateTarget = $state<StepAction | null>(null);
  let templateChannel = $state<Template['type']>('in_app');
  const estimate = $derived(creditMaximum(draft, workspace));
  const mutation = createMutation({ query: SaveCampaignDocument }),
    action = createAction();
  const lockedEntry = $derived(!!initial && initial.state !== 'draft');
  function keyFrom(name: string) {
    return name
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '_')
      .replace(/^_+|_+$/g, '')
      .slice(0, 100);
  }
  let inspector: HTMLElement;
  async function showStep(index: number) {
    selected = index;
    if (window.matchMedia('(max-width: 760px)').matches) {
      await tick();
      inspector.scrollIntoView({ block: 'start' });
      inspector.focus({ preventScroll: true });
    }
  }
  function addStep() {
    let n = draft.steps.length + 1;
    while (
      draft.steps.some((s) => s.key === 'step_' + n) ||
      initial?.steps.some((s) => s.key === 'step_' + n)
    )
      n++;
    draft.steps.push({ ...newStep(), key: 'step_' + n });
    void showStep(draft.steps.length - 1);
  }
  function removeStep() {
    draft.steps.splice(selected, 1);
    selected = Math.min(selected, draft.steps.length - 1);
  }
  function problem(step: Step, i: number) {
    if (!step.key || draft.steps.some((s, j) => i !== j && s.key === step.key))
      return 'Give this step a unique key.';
    if (!step.trigger) return 'Choose a trigger for this step.';
    if (!step.actions.length) return 'Add at least one action.';
    if (
      !Number.isInteger(step.delay_seconds) ||
      step.delay_seconds < 0 ||
      step.delay_seconds > 31536000
    )
      return 'Choose a delay from zero to 365 days.';
    for (const item of step.actions) {
      if (!item.action && !item.template) return 'Choose a message template.';
      const chosen = workspace.actions.find((a) => a.key === item.action);
      if (
        chosen?.trusted_only &&
        (!draft.entry_trigger.startsWith('host:') ||
          !(step.trigger === 'entry' || step.trigger.startsWith('host:')))
      )
        return chosen.name + ' requires confirmed events for enrollment and execution.';
      const missing = chosen?.schema.required?.find(
        (k) => item.settings[k] === undefined || item.settings[k] === '',
      );
      if (missing)
        return 'Complete ' + (chosen?.schema.properties?.[missing]?.title ?? missing) + '.';
    }
  }
  function submit(e: SubmitEvent) {
    e.preventDefault();
    return action.run(async () => {
      if (!draft.name.trim() || !draft.key || !draft.entry_trigger) {
        selected = -1;
        throw Error('Set the campaign name, key and enrollment trigger.');
      }
      if (!initial && workspace.campaigns.some((c) => c.key === draft.key)) {
        selected = -1;
        throw Error('A campaign already uses this key.');
      }
      for (let i = 0; i < draft.steps.length; i++) {
        const error = problem(draft.steps[i], i);
        if (error) {
          selected = i;
          throw Error('Step ' + (i + 1) + ': ' + error);
        }
      }
      dataOrThrow(await mutation.execute({ id: projectId, definition: $state.snapshot(draft) }));
      await onsaved();
    });
  }
  function describeTrigger(value: string) {
    return triggerName(value, events, segments);
  }
  function setTrigger(value: string) {
    if (current) current.trigger = value;
    else draft.entry_trigger = value;
  }
  async function created(key: string) {
    await onrefresh();
    if (modal === 'template' && templateTarget) templateTarget.template = key;
    if (modal === 'segment') setTrigger('segment:' + key);
    modal = null;
  }
  function setKey(step: Step, key: string) {
    if (step.key)
      for (const other of draft.steps) if (other.requires === step.key) other.requires = key;
    step.key = key;
  }
</script>

<form onsubmit={submit} class="cm-document">
  <div class="cm-titlebar">
    <div>
      <h1>{draft.name || 'New campaign'}</h1>
      <p class="cm-note">
        {initial ? initial.occupied + ' enrolled · ' + initial.state : 'Draft campaign'}
      </p>
    </div>
    <div class="cm-buttons">
      <Button variant="secondary" disabled={action.busy} onclick={oncancel}>Cancel</Button><Button
        type="submit"
        disabled={action.busy}>Save campaign</Button
      >
    </div>
  </div>
  {#if action.error}<p role="alert" class="cm-error">{action.error}</p>{/if}
  <div class="cm-workflow">
    <section class="cm-flow-map cm-surface" aria-label="Campaign workflow">
      <div class="cm-panel-head">
        <h2>Workflow</h2>
        <span class="cm-note"
          >{draft.steps.length} {draft.steps.length === 1 ? 'step' : 'steps'}</span
        >
      </div>
      <div class="cm-track">
        <button
          type="button"
          class="cm-flow-card"
          class:chosen={selected === -1}
          aria-pressed={selected === -1}
          onclick={() => showStep(-1)}
        >
          <span class="cm-node cm-entry-icon" aria-hidden="true">↳</span><span
            ><small>Enrollment</small><strong
              >{draft.entry_trigger
                ? describeTrigger(draft.entry_trigger)
                : 'Choose how people enter'}</strong
            >
            {#if draft.maximum}<span class="cm-note">Up to {draft.maximum} participants</span
              >{/if}</span
          >
        </button>
        {#each draft.steps as s, i}
          <button
            type="button"
            class="cm-flow-card"
            class:chosen={selected === i}
            aria-pressed={selected === i}
            onclick={() => showStep(i)}
          >
            <span class="cm-node" aria-hidden="true">{i + 1}</span><span
              ><small>Step {i + 1}</small><strong>{stepTitle(s, workspace)}</strong>
              <span class="cm-note"
                >{timing(s.delay_seconds) +
                  (s.delay_seconds ? ' after ' : ' on ') +
                  describeTrigger(
                    s.trigger === 'entry' && draft.entry_trigger ? draft.entry_trigger : s.trigger,
                  )}</span
              ></span
            >
          </button>
        {/each}
        <button
          class="cm-add-step"
          type="button"
          disabled={draft.steps.length >= 64}
          onclick={addStep}>+ Add step</button
        >
      </div>
    </section>
    <section
      class="cm-surface cm-inspector"
      bind:this={inspector}
      tabindex="-1"
      aria-label="Selected settings"
    >
      {#if current}
        {#key selected}
          <header class="cm-panel-head">
            <div>
              <p class="cm-section-label">Step {selected + 1}</p>
              <h2>{stepTitle(current, workspace)}</h2>
            </div>
          </header>
          <fieldset class="cm-panel-body cm-fields" disabled={action.busy}>
            <div class="cm-form-group">
              <h3>When it runs</h3>
              <TriggerField
                value={current.trigger}
                {events}
                {segments}
                allowEnrollment
                onchange={setTrigger}
                oncreate={() => (modal = 'segment')}
              />
              <DelayField
                value={current.delay_seconds}
                onchange={(seconds) => (current.delay_seconds = seconds)}
              />
            </div>
            <StepActions
              step={current}
              {workspace}
              oncreate={(item, channel) => {
                templateTarget = item;
                templateChannel = channel;
                modal = 'template';
              }}
              isRequired={(id) =>
                current.actions.some((a) => a.after === id) ||
                draft.steps.some((s) => s.requires === current.key && s.requires_action === id)}
              onremove={(id) => {
                current.actions = current.actions.filter((a) => a.id !== id);
              }}
            />
            <details class="cm-disclosure">
              <summary>Execution rules</summary>
              <div class="cm-fields">
                <label
                  >Frequency<select
                    value={typeof current.frequency === 'object' ? 'up_to' : current.frequency}
                    onchange={(e) =>
                      (current.frequency =
                        e.currentTarget.value === 'up_to'
                          ? { up_to: 2 }
                          : (e.currentTarget.value as 'once' | 'each_entry'))}
                  >
                    <option value="once">Once per person</option><option value="each_entry"
                      >Each matching trigger</option
                    ><option value="up_to">Up to a limit</option></select
                  ></label
                >
                {#if typeof current.frequency === 'object'}<label
                    >Maximum executions<input
                      type="number"
                      min="1"
                      required
                      bind:value={current.frequency.up_to}
                    /></label
                  >{/if}
                <label
                  >After successful step<select
                    value={current.requires ?? ''}
                    onchange={(e) => {
                      current.requires = e.currentTarget.value || null;
                      current.requires_action = null;
                    }}
                  >
                    <option value="">No prerequisite</option
                    >{#each draft.steps.slice(0, selected) as prev, i}<option value={prev.key}
                        >Step {i + 1} · {stepTitle(prev, workspace)}</option
                      >{/each}</select
                  ></label
                >
                {#if current.requires}<label
                    >Successful action<select bind:value={current.requires_action}>
                      <option value={null}>Any independent action</option>
                      {#each draft.steps.find((s) => s.key === current.requires)?.actions ?? [] as item}<option
                          value={item.id}>{actionTitle(item, workspace)}</option
                        >{/each}
                    </select></label
                  >{/if}
                <label
                  >Condition variable<input
                    value={current.condition ?? ''}
                    oninput={(e) => (current.condition = e.currentTarget.value || null)}
                  /></label
                >
                <label
                  >Step key<input
                    required
                    value={current.key}
                    disabled={initial?.steps.some((s) => s.key === current.key)}
                    oninput={(e) => setKey(current, e.currentTarget.value)}
                  /></label
                >
              </div>
            </details>
            {#if draft.steps.length > 1}<div>
                <Button
                  size="sm"
                  variant="danger-ghost"
                  disabled={draft.steps.some((s) => s.requires === current.key)}
                  title={draft.steps.some((s) => s.requires === current.key)
                    ? 'Remove the dependency from the other step first.'
                    : undefined}
                  onclick={removeStep}>Remove step</Button
                >
              </div>{/if}
          </fieldset>
        {/key}
      {:else}
        <header class="cm-panel-head">
          <div>
            <p class="cm-section-label">Campaign entry</p>
            <h2>Enrollment</h2>
          </div>
        </header>
        <fieldset class="cm-panel-body cm-fields" disabled={action.busy}>
          <label
            >Campaign name<input
              required
              maxlength="150"
              value={draft.name}
              oninput={(e) => {
                draft.name = e.currentTarget.value;
                if (!keyOverride) draft.key = keyFrom(draft.name);
              }}
              placeholder="e.g. New member welcome"
            /></label
          >
          <div class="cm-form-group">
            <h3>Who enters</h3>
            <TriggerField
              value={draft.entry_trigger}
              disabled={lockedEntry}
              {events}
              {segments}
              onchange={setTrigger}
              oncreate={() => (modal = 'segment')}
            />
            {#if lockedEntry}<p class="cm-note">
                The enrollment trigger is fixed after activation.
              </p>{/if}
            <label
              >Maximum unique participants<input
                type="number"
                min="1"
                max="2147483647"
                placeholder="Unlimited"
                value={draft.maximum ?? ''}
                oninput={(e) =>
                  (draft.maximum = e.currentTarget.value ? e.currentTarget.valueAsNumber : null)}
              /></label
            >
            <p class="cm-note">Each person counts once for the lifetime of this campaign.</p>
            {#if estimate}<p><strong>{estimate}</strong></p>{/if}
          </div>
          <details class="cm-disclosure">
            <summary>Audience and schedule</summary>
            <div class="cm-fields">
              <label
                >Required campaign membership at execution<select
                  value={draft.audience_campaign ?? ''}
                  onchange={(e) => (draft.audience_campaign = e.currentTarget.value || null)}
                >
                  <option value="">All enrolled participants</option
                  >{#each workspace.campaigns.filter((c) => c.key !== draft.key) as c}<option
                      value={c.key}>{c.name}</option
                    >{/each}</select
                ></label
              >
              <label
                >Starts at (UTC)<input
                  type="datetime-local"
                  step="any"
                  value={draft.starts_at?.replace(/(?:Z|\+00:00)$/, '') ?? ''}
                  oninput={(e) =>
                    (draft.starts_at = e.currentTarget.value
                      ? new Date(e.currentTarget.value + 'Z').toISOString()
                      : null)}
                /></label
              >
              <label
                >Ends at (UTC)<input
                  type="datetime-local"
                  step="any"
                  value={draft.ends_at?.replace(/(?:Z|\+00:00)$/, '') ?? ''}
                  oninput={(e) =>
                    (draft.ends_at = e.currentTarget.value
                      ? new Date(e.currentTarget.value + 'Z').toISOString()
                      : null)}
                /></label
              >
              <label class="cm-checkbox"
                ><input type="checkbox" bind:checked={draft.first_occurrence} />Only the person's
                first recorded occurrence qualifies</label
              >
              {#if events.some((e) => e.key.startsWith('host:'))}
                <fieldset>
                  <legend>Prior confirmed events</legend>
                  <p class="cm-note">
                    Select events if participants must have at least one in their history.
                  </p>
                  {#each events.filter((e) => e.key.startsWith('host:')) as event}
                    <label class="cm-checkbox"
                      ><input
                        type="checkbox"
                        checked={draft.eligible_after?.includes(event.key) ?? false}
                        onchange={(e) => {
                          const current = draft.eligible_after ?? [];
                          draft.eligible_after = e.currentTarget.checked
                            ? [...current, event.key]
                            : current.filter((key) => key !== event.key);
                        }}
                      />{event.name}</label
                    >
                  {/each}
                </fieldset>
              {/if}
              <label class="cm-checkbox"
                ><input type="checkbox" bind:checked={draft.include_history} />Include historical
                matches</label
              >
            </div>
          </details>
          <details class="cm-disclosure" open={!draft.key && !!draft.name}>
            <summary>Campaign key</summary><label
              >Key<input
                required
                maxlength="100"
                bind:value={draft.key}
                disabled={!!initial}
                oninput={() => (keyOverride = true)}
              /></label
            >
          </details>
        </fieldset>
      {/if}
    </section>
  </div>
</form>
{#if modal}
  <EditorDialog
    label={modal === 'template' ? 'Create template' : 'Create segment'}
    showHeader={modal !== 'template'}
    busy={modalBusy}
    oncancel={() => (modal = null)}
  >
    {#if modal === 'template'}<TemplateEditor
        {projectId}
        {workspace}
        channel={templateChannel}
        trigger={current.trigger === 'entry' ? draft.entry_trigger : current.trigger}
        bind:busy={modalBusy}
        onsaved={created}
        oncancel={() => (modal = null)}
      />
    {:else}<SegmentForm
        {projectId}
        {funnels}
        {onfunnelschanged}
        bind:busy={modalBusy}
        onsaved={created}
        oncancel={() => (modal = null)}
      />{/if}
  </EditorDialog>
{/if}
