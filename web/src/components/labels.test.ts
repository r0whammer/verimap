import { describe, expect, it } from 'vitest';
import { CLASS_LABEL, FRESHNESS_LABEL } from './labels.ts';

describe('freshness labels', () => {
  it('names every freshness in words', () => {
    expect(FRESHNESS_LABEL).toEqual({
      active: 'Active',
      stale: 'Stale',
      expired: 'Expired',
    });
  });
});

describe('class labels', () => {
  it('names every entity class in words', () => {
    expect(Object.values(CLASS_LABEL)).toEqual([
      'Vehicle',
      'Person',
      'Animal',
      'Building',
      'Obstacle',
      'Sensor',
      'Unknown',
    ]);
  });
});
