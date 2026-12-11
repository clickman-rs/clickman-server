import { getContext, setContext } from 'svelte';
import type { Choice } from '../ui/choices';
const resource = Symbol('clickman-event-choices');
export function provideEventChoices(read: () => Choice[]) {
  setContext(resource, read);
}
export function getEventChoices(): () => Choice[] {
  return getContext(resource) ?? (() => []);
}
