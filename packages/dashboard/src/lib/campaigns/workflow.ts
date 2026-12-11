import type { Campaign, Definition, Step, StepAction, Workspace } from './types';
import { newStep } from './types';
import type { Choice } from '../ui/choices';
import { undeclaredEvents, type EventGroup } from '../events/catalog';

export function eventChoices(groups: EventGroup[], observed: { event: string }[]): Choice[] {
  const choices = new Map<string, Choice>();
  for (const group of groups)
    for (const event of group.events) {
      const key = (group.confirmed ? 'host:' : 'event:') + event.name;
      if (!choices.has(key))
        choices.set(key, {
          key,
          name: group.confirmed ? event.description || event.name : event.name,
          detail: group.confirmed
            ? 'Confirmed · ' + event.name
            : (group.source ?? 'ClickMan standard event'),
        });
    }
  for (const row of undeclaredEvents(observed, groups))
    choices.set('event:' + row.event, {
      key: 'event:' + row.event,
      name: row.event,
      detail: 'Recently observed',
    });
  return [...choices.values()];
}

export function draftCampaign(c?: Campaign, templates: Workspace['templates'] = []): Definition {
  if (!c)
    return {
      key: '',
      name: '',
      entry_trigger: '',
      first_occurrence: false,
      eligible_after: [],
      maximum: null,
      audience_campaign: null,
      starts_at: null,
      ends_at: null,
      include_history: false,
      steps: [{ ...newStep(), key: 'step_1' }],
    };
  const {
    key,
    name,
    entry_trigger,
    first_occurrence,
    eligible_after,
    maximum,
    audience_campaign,
    starts_at,
    ends_at,
    include_history,
    steps,
  } = c;
  return {
    key,
    name,
    entry_trigger,
    first_occurrence,
    eligible_after,
    maximum,
    audience_campaign,
    starts_at,
    ends_at,
    include_history,
    steps: (JSON.parse(JSON.stringify(steps)) as Step[]).map((step) => {
      if (!step.actions?.length) {
        step.actions = [];
        if (step.action)
          step.actions.push({
            id: 'action',
            action: step.action,
            settings: step.settings ?? {},
            after: null,
            template: null,
            channel: null,
          });
        if (step.template)
          step.actions.push({
            id: 'message',
            action: null,
            settings: {},
            after: step.action ? 'action' : null,
            template: step.template,
            channel: null,
          });
      }
      for (const item of step.actions)
        if (item.template)
          item.channel = templates.find((t) => t.key === item.template)?.definition.type ?? null;
      return { ...step, settings: {}, action: null, template: null };
    }),
  };
}

export const timeUnits = [
  { label: 'Days', seconds: 86400 },
  { label: 'Hours', seconds: 3600 },
  { label: 'Minutes', seconds: 60 },
  { label: 'Seconds', seconds: 1 },
];
export function unitFor(seconds: number) {
  return seconds
    ? (timeUnits.find((u) => seconds % u.seconds === 0) ?? timeUnits[timeUnits.length - 1])
    : timeUnits[0];
}
export function timing(seconds: number) {
  if (!seconds) return 'Immediately';
  const unit = unitFor(seconds),
    count = seconds / unit.seconds;
  return count + ' ' + (count === 1 ? unit.label.slice(0, -1) : unit.label).toLowerCase();
}
export function actionTitle(item: StepAction, workspace: Workspace) {
  if (item.action) return workspace.actions.find((a) => a.key === item.action)?.name ?? item.action;
  const channel =
    item.channel ?? workspace.templates.find((t) => t.key === item.template)?.definition.type;
  return (
    (channel === 'email' ? 'Send email' : 'Show in app') +
    (item.template ? ' · ' + item.template : '')
  );
}
export function stepTitle(step: Step, workspace: Workspace) {
  const items = step.actions ?? [];
  if (items.length)
    return actionTitle(items[0], workspace) + (items.length > 1 ? ' + ' + (items.length - 1) : '');
  if (step.action) return workspace.actions.find((a) => a.key === step.action)?.name ?? step.action;
  return step.template ?? 'Choose an action';
}
export function creditMaximum(draft: Definition, workspace: Workspace) {
  if (!draft.maximum) return '';
  const amounts: number[] = [];
  for (const step of draft.steps) {
    for (const item of step.actions) {
      const schema = workspace.actions.find((a) => a.key === item.action)?.schema;
      const field = Object.entries(schema?.properties ?? {}).find(
        ([, v]) => v['x-clickman-currency'] === 'USD',
      );
      if (!field) continue;
      const value = item.settings[field[0]];
      if (typeof value !== 'number' || value <= 0 || step.frequency === 'each_entry') return '';
      amounts.push(value * (typeof step.frequency === 'object' ? step.frequency.up_to : 1));
    }
  }
  const usd = (n: number) =>
    n.toLocaleString('en-US', {
      style: 'currency',
      currency: 'USD',
      maximumFractionDigits: 2,
      minimumFractionDigits: 0,
    });
  return amounts.length
    ? draft.maximum.toLocaleString('en-US') +
        ' participants × (' +
        amounts.map(usd).join(' + ') +
        ') = ' +
        usd(draft.maximum * amounts.reduce((a, b) => a + b, 0)) +
        ' maximum'
    : '';
}
export function triggerName(value: string, events: Choice[], segments: Choice[]) {
  if (value === 'entry') return 'campaign enrollment';
  return (
    [...events, ...segments].find((o) => o.key === value)?.name ??
    (value.split(':').slice(1).join(':') || 'Choose a trigger')
  );
}
