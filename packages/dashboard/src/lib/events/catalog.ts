/** An event catalog as `docs/PROTOCOL.md` defines it, read from a GraphQL `JSON` value. */
export interface CatalogProperty {
  name: string;
  description: string;
  /** `string`, `integer`, `number` or `boolean`; another type is shown as the server sent it. */
  type: string;
  /** The only strings the property takes. */
  values?: string[];
  /** A free-text string. */
  text: boolean;
  required: boolean;
}
export interface CatalogEvent {
  name: string;
  description: string;
  properties: CatalogProperty[];
}
/** The events of one catalog: a source's, or the standard events ClickMan's SDKs record. */
export interface EventGroup {
  /** `null` for the standard events. */
  source: string | null;
  confirmed?: boolean;
  savedAt: string | null;
  events: CatalogEvent[];
}

const record = (value: unknown): Record<string, unknown> | undefined =>
  value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
const string = (value: unknown) => (typeof value === 'string' ? value : '');
/** The named entries of a list; an unnamed or repeated name is skipped, the first one kept. */
function named<T extends { name: string }>(
  value: unknown,
  read: (item: Record<string, unknown>) => T,
) {
  const entries = new Map<string, T>();
  for (const item of Array.isArray(value) ? value : []) {
    const entry = record(item);
    const name = string(entry?.name);
    if (entry && name && !entries.has(name)) entries.set(name, read(entry));
  }
  return [...entries.values()];
}

function property(item: Record<string, unknown>): CatalogProperty {
  const values = Array.isArray(item.values)
    ? item.values.filter((entry): entry is string => typeof entry === 'string')
    : undefined;
  return {
    name: string(item.name),
    description: string(item.description),
    type: string(item.type) || 'unknown',
    ...(values ? { values } : {}),
    text: item.text === true,
    required: item.required === true,
  };
}

/** The declared events of a catalog, in declaration order; anything unreadable is skipped. */
export function catalogEvents(catalog: unknown): CatalogEvent[] {
  return named(record(catalog)?.events, (event) => ({
    name: string(event.name),
    description: string(event.description),
    properties: named(event.properties, property),
  }));
}

/** The standard events first, then each source's catalog. */
export function eventGroups(
  standard: unknown,
  catalogs: readonly { source: string; catalog: unknown; savedAt: string }[],
  confirmed: Record<string, string> = {},
): EventGroup[] {
  return [
    { source: null, savedAt: null, events: catalogEvents(standard) },
    ...(Object.keys(confirmed).length
      ? [
          {
            source: 'Confirmed events',
            savedAt: null,
            confirmed: true,
            events: Object.entries(confirmed).map(([name, description]) => ({
              name,
              description,
              properties: [],
            })),
          },
        ]
      : []),
    ...catalogs.map(({ source, catalog, savedAt }) => ({
      source,
      savedAt,
      events: catalogEvents(catalog),
    })),
  ];
}

/** The allowed strings of a property, `free text`, or a dash for a type without strings. */
export function allowed(property: CatalogProperty): string[] | 'free text' | '—' {
  if (property.values) return property.values;
  return property.text ? 'free text' : '—';
}

/**
 * The observed events, in report order, that no catalog of `groups` declares. Pass every group,
 * the standard events included: a name counts as declared when any catalog of the project declares it.
 */
export function undeclaredEvents<T extends { event: string }>(
  observed: readonly T[],
  groups: readonly EventGroup[],
): T[] {
  const declared = new Set(
    groups
      .filter((group) => !group.confirmed)
      .flatMap((group) => group.events.map((event) => event.name)),
  );
  return observed.filter((total) => !declared.has(total.event));
}
