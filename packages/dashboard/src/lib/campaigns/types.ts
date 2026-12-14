export type Value = string | number | boolean | null | Value[] | { [key: string]: Value };
export type Settings = Record<string, Value>;
export interface Schema {
  type?: string;
  title?: string;
  enum?: Value[];
  required?: string[];
  properties?: Record<string, Schema>;
  'x-clickman-currency'?: string;
  minimum?: number;
  maximum?: number;
  default?: Value;
}
export interface Action {
  key: string;
  name: string;
  schema: Schema;
  trusted_only: boolean;
}
export interface StepAction {
  id: string;
  action: string | null;
  channel: Template['type'] | null;
  settings: Settings;
  template: string | null;
  after: string | null;
}
export interface Step {
  actions: StepAction[];
  requires_action?: string | null;
  key: string;
  trigger: string;
  delay_seconds: number;
  frequency: 'once' | 'each_entry' | { up_to: number };
  action: string | null;
  settings: Settings;
  template: string | null;
  requires: string | null;
  condition: string | null;
}
export interface Definition {
  key: string;
  name: string;
  entry_trigger: string;
  first_occurrence?: boolean;
  eligible_after?: string[];
  maximum: number | null;
  audience_campaign: string | null;
  starts_at: string | null;
  ends_at: string | null;
  include_history: boolean;
  steps: Step[];
}
export interface Campaign extends Definition {
  id: string;
  state: string;
  occupied: number;
}
export interface Template {
  type: 'email' | 'in_app';
  presentation?: 'modal' | 'notification';
  text: string;
  title?: string;
  button?: { label: string; action: string };
  subject?: string;
  from?: string;
  reply_to?: string;
  stream?: string;
  html?: string;
}
export interface EmailStream {
  key: string;
  name: string;
  class: 'marketing' | 'transactional';
  adapter: string;
  external_id: string;
}
export interface EmailSettings {
  providers: { key: string; source: 'environment' | 'stored' | 'missing' }[];
  streams: EmailStream[];
}
export interface Workspace {
  email?: EmailSettings;
  actions: Action[];
  host_events: Record<string, string>;
  sample: Settings;
  segment_samples?: Partial<Record<Template['type'], Settings>>;
  samples?: Partial<Record<Template['type'], Settings>>;
  campaigns: Campaign[];
  templates: { key: string; version: number; definition: Template }[];
}
export const newStep = (): Step => ({
  key: '',
  trigger: 'entry',
  delay_seconds: 0,
  frequency: 'once',
  actions: [],
  action: null,
  template: null,
  requires: null,
  condition: null,
  settings: {},
});
