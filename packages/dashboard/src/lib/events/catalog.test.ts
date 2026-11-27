import { readFileSync } from 'node:fs';
import { expect, test } from 'vitest';
import { allowed, catalogEvents, eventGroups, undeclaredEvents } from './catalog';

const fixture: { catalog: unknown } = JSON.parse(
  readFileSync(new URL('../../../../../protocol/fixtures/catalog.json', import.meta.url), 'utf8'),
);

test('the protocol fixture reads as its events and properties in declaration order', () => {
  const [exported, created] = catalogEvents(fixture.catalog);
  expect(exported.name).toBe('export_completed');
  expect(exported.description).toBe('Export wrote every file and they are ready to use.');
  expect(exported.properties.map((property) => property.name)).toEqual([
    'format',
    'mode',
    'tracks',
    'duration_seconds',
    'normalized',
    'title',
  ]);
  expect(exported.properties[0]).toEqual({
    name: 'format',
    description: 'File format of the export.',
    type: 'string',
    values: ['wav', 'flac'],
    text: false,
    required: true,
  });
  expect(exported.properties.map(allowed)).toEqual([
    ['wav', 'flac'],
    ['full_mix', 'per_track'],
    '—',
    '—',
    '—',
    'free text',
  ]);
  expect(created).toEqual({
    name: 'project_created',
    description: 'A new empty project was created.',
    properties: [],
  });
});

test('an unreadable catalog has no events; unreadable and repeated entries are skipped', () => {
  for (const catalog of [null, 'events', [], {}, { events: 'export_completed' }])
    expect(catalogEvents(catalog)).toEqual([]);
  const events = catalogEvents({
    events: [
      null,
      { description: 'No name.', properties: [] },
      {
        name: 'checkout',
        properties: [
          { name: '', type: 'boolean', required: true },
          'plan',
          { name: 'plan', type: 'string', values: ['free', 7, 'paid'], required: 'yes' },
          { name: 'total' },
          { name: 'plan', type: 'boolean', required: true },
        ],
      },
      { name: 'checkout', description: 'Declared twice.', properties: [] },
    ],
  });
  expect(events).toEqual([
    {
      name: 'checkout',
      description: '',
      properties: [
        {
          name: 'plan',
          description: '',
          type: 'string',
          values: ['free', 'paid'],
          text: false,
          required: false,
        },
        { name: 'total', description: '', type: 'unknown', text: false, required: false },
      ],
    },
  ]);
});

test('the standard events come before each source catalog', () => {
  const groups = eventGroups({ version: 1, events: [] }, [
    { source: 'desktop', catalog: fixture.catalog, savedAt: '2026-11-26T09:30:00Z' },
  ]);
  expect(groups.map(({ source, savedAt, events }) => [source, savedAt, events.length])).toEqual([
    [null, null, 0],
    ['desktop', '2026-11-26T09:30:00Z', 2],
  ]);
});

test('observed events that no catalog declares are undeclared, in report order', () => {
  const groups = eventGroups(
    {
      version: 1,
      events: [{ name: 'app_opened', description: 'Opened.', properties: [] }],
    },
    [
      { source: 'desktop', catalog: fixture.catalog, savedAt: '2026-11-26T09:30:00Z' },
      { source: 'api', catalog: { version: 1, events: [] }, savedAt: '2026-11-26T09:30:00Z' },
    ],
  );
  const observed = [
    { event: 'legacy_clicked', events: 9, actors: 2 },
    { event: 'export_completed', events: 5, actors: 1 },
    { event: 'app_opened', events: 3, actors: 1 },
    { event: 'checkout', events: 1, actors: 1 },
  ];
  expect(undeclaredEvents(observed, groups)).toEqual([observed[0], observed[3]]);
  expect(undeclaredEvents([], groups)).toEqual([]);
});
