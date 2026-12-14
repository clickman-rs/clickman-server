import type { Component, Snippet } from 'svelte';
import type { CachebayInstance } from 'cachebay';

export const clickmanSections = [
  'overview',
  'retention',
  'funnels',
  'segments',
  'campaigns',
  'templates',
  'events',
  'settings',
] as const;
export type WebhookCreator = (input: {
  projectId: string;
  segmentId: string;
  name: string;
  kind: string;
  url: string;
  signingSecret: string;
}) => Promise<void>;
export type ClickmanSection = (typeof clickmanSections)[number];
export type DestinationCreator = (input: {
  projectId: string;
  name: string;
  mixpanelProjectId: string;
  username: string;
  secret: string;
  region: string;
}) => Promise<void>;

export type EditorRoute = 'new' | { id: string };
export type OpenEditor = (editor?: EditorRoute) => void;

export interface ClickmanRoute {
  editor?: EditorRoute;
  projectId: string | null;
  section: ClickmanSection;
}

export interface InAppPreviewProps {
  title?: string;
  presentation: 'modal' | 'notification';
  button?: { label: string; action: string };
  html: boolean;
  body: Snippet<[theme?: 'light' | 'dark']>;
}

export interface ClickmanWorkspaceProps {
  inAppPreview?: Component<InAppPreviewProps>;
  client: CachebayInstance;
  route: ClickmanRoute;
  onnavigate: (route: ClickmanRoute) => void | Promise<void>;
  createWebhook?: WebhookCreator;
  createDestination?: DestinationCreator;
  allowAccessKeys?: boolean;
  maxRetentionDays?: number;
}
