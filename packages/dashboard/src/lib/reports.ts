export interface ActiveDay {
  day: string;
  dau: number;
  wau: number;
  mau: number;
}
export interface Cohort {
  day: string;
  size: number;
  d1: number | null;
  d7: number | null;
  d30: number | null;
}
export type ReturnDay = 'd1' | 'd7' | 'd30';
export interface EventTotal {
  event: string;
  events: number;
  actors: number;
}
export interface FunnelReport {
  key: string;
  name: string;
  steps: { events: string[]; actors: number; median_seconds: number | null }[];
  breakdown_key: string | null;
  breakdown: { value: unknown; actors: number[] }[];
}
export interface Settings {
  allowed_origins?: string[];
  filter_fragments: string[];
  max_event_age_days: number;
  dedup_window_days: number;
  retention_days: number | null;
  rotation_lag_seconds: number;
  rate_limit: { per_second: number; burst: number };
}
export const number = (n: number) => n.toLocaleString();
export const percentage = (count: number | null, total: number) =>
  count === null ? '—' : `${total ? Math.round((count / total) * 100) : 0}%`;

const dayFormat = new Intl.DateTimeFormat(undefined, {
  month: 'short',
  day: 'numeric',
  timeZone: 'UTC',
});
/** A report day, `YYYY-MM-DD` in UTC, as people read it. */
export const shortDay = (day: string) => dayFormat.format(new Date(`${day}T00:00:00Z`));

const units = [
  ['d', 86_400],
  ['h', 3_600],
  ['m', 60],
  ['s', 1],
] as const;
/** A duration in its largest unit and the next one: `45s`, `1m 30s`, `3h 5m`, `2d`. */
export function elapsed(seconds: number): string {
  const total = Math.max(0, Math.round(seconds));
  const largest = units.findIndex(([, size]) => total >= size);
  if (largest === -1) return '0s';
  const [unit, size] = units[largest];
  const parts = [`${Math.floor(total / size)}${unit}`];
  const next = units[largest + 1];
  const rest = next ? Math.floor((total % size) / next[1]) : 0;
  if (next && rest) parts.push(`${rest}${next[0]}`);
  return parts.join(' ');
}

/** The share of a cohort that came back, or null while the cohort is too young to tell. */
export const rate = (count: number | null, size: number) =>
  count === null ? null : size ? count / size : 0;
export const share = (ratio: number | null) =>
  ratio === null ? '—' : `${Math.round(ratio * 100)}%`;

/** The return rate over every cohort old enough to show that day, weighted by cohort size. */
export function overallRetention(cohorts: Cohort[], day: ReturnDay): number | null {
  let returned = 0;
  let size = 0;
  for (const cohort of cohorts) {
    const count = cohort[day];
    if (count === null) continue;
    returned += count;
    size += cohort.size;
  }
  return size ? returned / size : null;
}
