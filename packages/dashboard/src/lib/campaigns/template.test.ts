import { describe, it, expect } from 'vitest';
import { variables, fromText, fields } from './template';

describe('template samples', () => {
  it('accepts JSON5 but never silently serializes non-JSON numbers', () => {
    expect(variables("{// test\n name:'D',}")).toEqual({ name: 'D' });
    for (const value of ['null', '[]', '{n: Infinity}', '{n:NaN}'])
      expect(() => variables(value)).toThrow();
  });
  it('shows nested trigger fields with their samples', () => {
    expect(fields({ segment: { name: 'Members' } })).toEqual([
      { name: 'segment.name', example: 'Members', description: 'Segment name' },
    ]);
  });
  it('escapes plain text without rewriting Liquid comparisons', () => {
    expect(fromText('{% if x < 4 %}A & B{% endif %}\n\n<text>')).toEqual(
      '<p>{% if x < 4 %}A &amp; B{% endif %}</p>\n\n<p>&lt;text&gt;</p>',
    );
  });
});
