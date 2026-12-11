<script lang="ts">
  import Button from '../ui/Button.svelte';
  import ResourcePicker from '../ui/ResourcePicker.svelte';
  import SchemaFields from './SchemaFields.svelte';
  import { actionTitle } from './workflow';
  import type { Step, StepAction, Template, Workspace } from './types';
  let {
    step,
    workspace,
    oncreate,
    onremove,
    isRequired,
  }: {
    step: Step;
    workspace: Workspace;
    oncreate: (item: StepAction, channel: Template['type']) => void;
    onremove: (id: string) => void;
    isRequired: (id: string) => boolean;
  } = $props();
  let adding = $state(false);
  function add(action: string | null, channel: Template['type'] | null) {
    const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
      byte.toString(16).padStart(2, '0'),
    ).join('');
    step.actions.push({ id, action, channel, after: null, settings: {}, template: null });
    adding = false;
  }
  function canMove(i: number, delta: number) {
    const other = step.actions[i + delta];
    return (
      other && (delta < 0 ? step.actions[i].after !== other.id : other.after !== step.actions[i].id)
    );
  }
  function move(i: number, delta: number) {
    const [item] = step.actions.splice(i, 1);
    step.actions.splice(i + delta, 0, item);
  }
</script>

<div class="cm-form-group">
  <h3>What happens</h3>
  {#each step.actions as item, i (item.id)}
    <section class="cm-surface cm-fields action-card" aria-label={'Action ' + (i + 1)}>
      <div class="cm-panel-head">
        <strong>{i + 1}. {actionTitle(item, workspace)}</strong>
        <div class="cm-buttons">
          <Button
            variant="ghost"
            size="sm"
            aria-label="Move action up"
            disabled={!canMove(i, -1)}
            onclick={() => move(i, -1)}>↑</Button
          >
          <Button
            variant="ghost"
            size="sm"
            aria-label="Move action down"
            disabled={!canMove(i, 1)}
            onclick={() => move(i, 1)}>↓</Button
          >
          <Button
            variant="danger-ghost"
            size="sm"
            disabled={isRequired(item.id)}
            title={isRequired(item.id)
              ? 'Remove the dependency from the other action or step first.'
              : undefined}
            onclick={() => onremove(item.id)}>Remove</Button
          >
        </div>
      </div>
      {#each workspace.actions.filter((a) => a.key === item.action) as descriptor}
        <SchemaFields
          schema={descriptor.schema}
          values={item.settings}
          onchange={(v) => (item.settings = v)}
        />
      {/each}
      {#if item.channel}
        <ResourcePicker
          label="Message template"
          value={item.template ?? ''}
          empty="Choose a template"
          options={workspace.templates
            .filter((t) => t.definition.type === item.channel)
            .map((t) => ({ key: t.key, name: t.key }))}
          onchange={(key) => (item.template = key || null)}
          createLabel="Create template"
          oncreate={() => oncreate(item, item.channel!)}
        />
        {#if item.channel === 'email' && item.template}<p class="cm-note">
            Email stream · {workspace.templates.find((t) => t.key === item.template)?.definition
              .stream ?? 'onboarding'}
          </p>{/if}
      {/if}
      {#if i > 0}<label
          >Run after<select bind:value={item.after}>
            <option value={null}>Independently</option>
            {#each step.actions.slice(0, i) as prev, j}<option value={prev.id}
                >Success of {j + 1}. {actionTitle(prev, workspace)}</option
              >{/each}
          </select></label
        >{/if}
    </section>
  {/each}
  {#if adding}
    <div class="cm-buttons action-menu" aria-label="Available actions">
      {#each workspace.actions as a}<Button variant="secondary" onclick={() => add(a.key, null)}
          >{a.name}</Button
        >{/each}
      <Button variant="secondary" onclick={() => add(null, 'in_app')}>Show in app</Button>
      <Button variant="secondary" onclick={() => add(null, 'email')}>Send email</Button>
      <Button variant="ghost" onclick={() => (adding = false)}>Cancel</Button>
    </div>
  {:else}<Button
      variant="secondary"
      disabled={step.actions.length >= 32}
      onclick={() => (adding = true)}>+ Add action</Button
    >{/if}
</div>

<style>
  .action-card {
    padding: 0.75rem;
    margin-block: 0.5rem;
  }
  .action-card .cm-panel-head {
    padding: 0;
    flex-wrap: wrap;
  }
  .action-menu {
    flex-wrap: wrap;
  }
</style>
