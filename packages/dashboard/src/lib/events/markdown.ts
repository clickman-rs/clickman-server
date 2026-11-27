import { allowed, type CatalogProperty, type EventGroup } from './catalog';

const lineBreak = /\r\n|\r|\n/g;

/** A table cell: escaped pipes and `<br>` for line breaks keep the row in one piece. A run of
 * backslashes before a pipe is doubled, so it cannot escape the backslash that escapes the pipe. */
export function cell(text: string): string {
  return text
    .replace(/\\+(?=\|)/g, (run) => run + run)
    .replaceAll('|', '\\|')
    .replace(lineBreak, '<br>');
}

/** A code span long enough to hold any backticks in the text. */
export function code(text: string): string {
  const inline = text.replace(lineBreak, ' ');
  const longest = Math.max(0, ...Array.from(inline.matchAll(/`+/g), (run) => run[0].length));
  const fence = '`'.repeat(longest + 1);
  const padded =
    /^`|`$/.test(inline) || (/^ .* $/.test(inline) && inline.trim()) ? ` ${inline} ` : inline;
  return fence + padded + fence;
}

/** A save time as `2026-11-26 09:30 UTC`, so the document reads the same in any time zone. */
export function savedTime(savedAt: string): string {
  const time = new Date(savedAt);
  return Number.isNaN(time.getTime())
    ? savedAt
    : `${time.toISOString().slice(0, 16).replace('T', ' ')} UTC`;
}

function row(property: CatalogProperty): string {
  const values = allowed(property);
  return `| ${[
    code(property.name),
    property.type,
    Array.isArray(values) ? values.map(code).join(', ') : values,
    property.required ? 'required' : 'optional',
    property.description,
  ]
    .map(cell)
    .join(' | ')} |`;
}

/** A Markdown document of the given events: a title, then a section for each event. */
export function catalogMarkdown(title: string, groups: readonly EventGroup[]): string {
  const sections = groups.flatMap(({ source, savedAt, events }) =>
    events.map((event) =>
      [
        `## ${event.name}`,
        source === null
          ? 'ClickMan standard event'
          : `Source: ${code(source)}${savedAt ? ` · saved ${savedTime(savedAt)}` : ''}`,
        ...(event.description ? [event.description] : []),
        event.properties.length
          ? [
              '| Property | Type | Values | Required | Description |',
              '| --- | --- | --- | --- | --- |',
              ...event.properties.map(row),
            ].join('\n')
          : 'No properties.',
      ].join('\n\n'),
    ),
  );
  return [`# ${title.replace(lineBreak, ' ')}`, ...(sections.length ? sections : ['No events.'])]
    .join('\n\n')
    .concat('\n');
}
