import { expect, test } from 'vitest';
import { elapsed, overallRetention, type Cohort } from './reports';

const cohort = (size: number, d1: number | null, d30: number | null): Cohort => ({
  day: '2026-10-01',
  size,
  d1,
  d7: null,
  d30,
});

test('a duration reads in its largest unit and the next one', () => {
  expect([45, 90, 3_725, 183_600].map(elapsed)).toEqual(['45s', '1m 30s', '1h 2m', '2d 3h']);
});

test('a duration does not skip an empty unit to show a smaller one', () => {
  expect(elapsed(86_405)).toBe('1d');
});

test('overall retention weights each cohort by its size and skips cohorts too young to tell', () => {
  const cohorts = [cohort(10, 5, null), cohort(30, 3, 6)];
  expect(overallRetention(cohorts, 'd1')).toBe(8 / 40);
  expect(overallRetention(cohorts, 'd30')).toBe(6 / 30);
});

test('overall retention is unknown until some cohort is old enough', () => {
  expect(overallRetention([cohort(10, 5, null)], 'd30')).toBeNull();
});
