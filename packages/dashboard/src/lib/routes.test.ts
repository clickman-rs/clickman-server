import { describe, expect, it } from 'vitest';
import { clickmanRoutePath, parseClickmanRoute } from './routes';
import type { ClickmanRoute } from './types';
const projectId = '90a6a54c-0ccf-489b-8bb3-09115ae56807';

describe('dashboard editor URLs', () => {
  it.each(['new', '.', '..', 'launch-day-3'])(
    'round-trips the template key %s through a browser URL',
    (key) => {
      const route: ClickmanRoute = { projectId, section: 'templates', editor: { id: key } };
      const path = new URL(clickmanRoutePath(route), 'https://example.test').pathname;
      expect(parseClickmanRoute(path.slice(1).split('/'))).toEqual(route);
    },
  );
  it('opens funnel keys and canonicalizes UUID resources', () => {
    expect(parseClickmanRoute([projectId, 'funnels', 'edit', 'activation'])).toMatchObject({
      editor: { id: 'activation' },
    });
    expect(
      parseClickmanRoute([projectId.toUpperCase(), 'segments', 'edit', projectId.toUpperCase()]),
    ).toMatchObject({ projectId, editor: { id: projectId } });
  });
  it('rejects unsupported editor paths', () => {
    expect(parseClickmanRoute([projectId, 'campaigns', 'edit', 'missing'])).toBeUndefined();
    expect(parseClickmanRoute([projectId, 'events', 'new'])).toBeUndefined();
    expect(parseClickmanRoute([projectId, 'templates', 'new', 'extra'])).toBeUndefined();
  });
});
