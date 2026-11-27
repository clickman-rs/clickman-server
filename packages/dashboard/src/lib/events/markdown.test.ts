import { readFileSync } from 'node:fs';
import { expect, test } from 'vitest';
import { eventGroups } from './catalog';
import { catalogMarkdown, cell, code, savedTime } from './markdown';

const read = (path: string): unknown =>
  JSON.parse(readFileSync(new URL(`../../../../../protocol/${path}`, import.meta.url), 'utf8'));
const fixture = (read('fixtures/catalog.json') as { catalog: unknown }).catalog;
const standard = read('standard-events.json');

test('a source catalog becomes one section per event with a table of its properties', () => {
  const [, desktop] = eventGroups({ version: 1, events: [] }, [
    { source: 'desktop', catalog: fixture, savedAt: '2026-11-26T09:30:00Z' },
  ]);
  expect(catalogMarkdown('Demo event catalog', [desktop])).toBe(`# Demo event catalog

## export_completed

Source: \`desktop\` · saved 2026-11-26 09:30 UTC

Export wrote every file and they are ready to use.

| Property | Type | Values | Required | Description |
| --- | --- | --- | --- | --- |
| \`format\` | string | \`wav\`, \`flac\` | required | File format of the export. |
| \`mode\` | string | \`full_mix\`, \`per_track\` | required | Whether one mix or one file per track was written. |
| \`tracks\` | integer | — | required | How many tracks the export contains. |
| \`duration_seconds\` | number | — | optional | Length of the exported audio in seconds. |
| \`normalized\` | boolean | — | optional | Whether loudness normalization was applied. |
| \`title\` | string | free text | optional | Title the user gave the export. |

## project_created

Source: \`desktop\` · saved 2026-11-26 09:30 UTC

A new empty project was created.

No properties.
`);
});

test('standard events are marked as recorded by ClickMan', () => {
  const markdown = catalogMarkdown('Standard events', eventGroups(standard, []));
  expect(markdown).toContain(
    '## app_opened\n\nClickMan standard event\n\nThe application was launched or came back to the foreground.\n\n',
  );
  expect(markdown).toContain('## app_backgrounded\n\nClickMan standard event\n\n');
  expect(markdown).not.toContain('Source:');
});

test('pipes and line breaks in a cell cannot break its table row', () => {
  const [, web] = eventGroups(null, [
    {
      source: 'web',
      savedAt: '2026-11-26T09:30:00Z',
      catalog: {
        version: 1,
        events: [
          {
            name: 'searched',
            description: 'A search ran.',
            properties: [
              {
                name: 'scope',
                description: 'Where | how\nfar, as a\r\npath\\|segment.',
                type: 'string',
                values: ['a|b', 'tick`s', '`quoted`'],
                required: true,
              },
            ],
          },
        ],
      },
    },
  ]);
  expect(catalogMarkdown('Web | catalog\nv2', [web]).split('\n')).toEqual(
    expect.arrayContaining([
      '# Web | catalog v2',
      '| `scope` | string | `a\\|b`, ``tick`s``, `` `quoted` `` | required | Where \\| how<br>far, as a<br>path\\\\\\|segment. |',
    ]),
  );
  expect(cell('a|b\nc')).toBe('a\\|b<br>c');
  expect(cell('a\\\\|b')).toBe('a\\\\\\\\\\|b');
  expect(code(' padded ')).toBe('`  padded  `');
  expect(code('two\nlines')).toBe('`two lines`');
});

test('a filter without events still makes a document', () => {
  expect(catalogMarkdown('Empty', [{ source: 'ios', savedAt: null, events: [] }])).toBe(
    '# Empty\n\nNo events.\n',
  );
  expect(savedTime('yesterday')).toBe('yesterday');
});
