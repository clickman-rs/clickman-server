import { clickmanSections, type ClickmanRoute, type ClickmanSection } from './types';

const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const editors = new Set(['funnels', 'segments', 'campaigns', 'templates']);

export function parseClickmanRoute(parts: string[]): ClickmanRoute | undefined {
  if (!parts.length) return { projectId: null, section: 'overview' };
  const [id, raw, action, resource] = parts;
  const section = raw as ClickmanSection;
  if (!uuid.test(id) || !clickmanSections.includes(section)) return;
  const route = { projectId: id.toLowerCase(), section };
  if (parts.length === 2) return route;
  if (!editors.has(section)) return;
  if (parts.length === 3 && action === 'new') return { ...route, editor: 'new' };
  if (parts.length !== 4 || action !== 'edit') return;
  if (section === 'templates' || section === 'funnels') {
    const key = resource === '~.' || resource === '~..' ? resource.slice(1) : resource;
    if (/^[a-zA-Z0-9_.-]{1,100}$/.test(key)) return { ...route, editor: { id: key } };
  } else if (uuid.test(resource)) return { ...route, editor: { id: resource.toLowerCase() } };
}

export function clickmanRoutePath(route: ClickmanRoute): string {
  if (!route.projectId) return '';
  const path = '/' + encodeURIComponent(route.projectId) + '/' + route.section;
  if (!route.editor) return path;
  if (route.editor === 'new') return path + '/new';
  // A pair of dots is a valid template key and a reserved URL path segment.
  const key = route.editor.id;
  return path + '/edit/' + (key === '.' || key === '..' ? '~' + key : encodeURIComponent(key));
}
