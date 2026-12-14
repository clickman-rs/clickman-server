import JSON5 from 'json5';
import type { Workspace, Settings, Value, Template } from './types';

export const previewKey = Symbol('In-app preview');

export function variables(source: string): Settings {
  const data: unknown = JSON5.parse(source, (_k: string, v: unknown) => {
    if (typeof v === 'number' && !Number.isFinite(v))
      throw new Error('Use a finite number in sample data.');
    return v;
  });
  if (!data || Array.isArray(data) || typeof data !== 'object')
    throw new Error('Liquid variables must be a JSON5 object.');
  return data as Settings;
}
export function sampleFor(workspace: Workspace, type: Template['type'], segment: boolean) {
  return (
    (segment ? workspace.segment_samples?.[type] : undefined) ??
    workspace.samples?.[type] ??
    workspace.sample
  );
}
export function templateTriggers(workspace: Workspace, key?: string) {
  if (!key) return [];
  const result = new Set<string>();
  for (const campaign of workspace.campaigns)
    for (const step of campaign.steps) {
      if (step.template === key || step.actions?.some((a) => a.template === key))
        result.add(step.trigger === 'entry' ? campaign.entry_trigger : step.trigger);
    }
  return [...result];
}
const descriptions: Record<string, string> = {
  externalId: 'Recipient account ID',
  campaign: 'Campaign key',
  step: 'Campaign step key',
  enteredAt: 'Segment entry time',
  qualifiedAt: 'Time the recipient qualified',
  ordinal: 'Entry number',
  'segment.key': 'Segment key',
  'segment.id': 'Segment ID',
  'segment.name': 'Segment name',
  'segment.revision': 'Segment revision',
  projectId: 'Project ID',
  email: 'Recipient email address',
  id: 'Entry ID',
  type: 'Trigger type',
};
export interface Field {
  name: string;
  example: string;
  description: string;
}
export function fields(values: Settings): Field[] {
  const output: Field[] = [];
  function visit(name: string, value: Value) {
    if (value && typeof value === 'object' && !Array.isArray(value)) {
      for (const [key, v] of Object.entries(value)) visit(name ? name + '.' + key : key, v);
    } else
      output.push({
        name,
        example: String(value ?? ''),
        description:
          descriptions[name] ?? 'Project field · ' + (Array.isArray(value) ? 'list' : typeof value),
      });
  }
  visit('', values);
  return output;
}
export function fromText(text: string) {
  const escaped = text
    .trim()
    .split(/({{[\s\S]*?}}|{%[\s\S]*?%})/g)
    .map((part, index) =>
      index % 2
        ? part
        : part.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;'),
    )
    .join('');
  return escaped
    .split(/\n\s*\n/)
    .map((p) => '<p>' + p.replaceAll('\n', '<br>') + '</p>')
    .join('\n\n');
}

// Keep this before all draft markup. The preview is inert even with a host-provided frame.
export function frame(html: string, theme: 'light' | 'dark' = 'light') {
  return (
    "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'\">" +
    '<style>:where(html,body){margin:0;padding:0;background:transparent;overflow-wrap:anywhere;color:' +
    (theme === 'dark' ? '#ededed' : '#202124') +
    ';font:14px/1.5 system-ui}a{pointer-events:none}</style>' +
    html
  );
}
