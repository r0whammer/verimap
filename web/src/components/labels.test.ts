import { describe, expect, it } from 'vitest';
import type { GatewayStatusDto } from '../generated/protocol.ts';
import {
  CLASS_LABEL,
  FRESHNESS_LABEL,
  GATEWAY_STATE_LABEL,
  WALK_ORIGIN,
  gatewayDetail,
  pendingLabel,
} from './labels.ts';

describe('walk origin labels', () => {
  it('says whether a walk is indoor or GPS anchored', () => {
    expect(Object.keys(WALK_ORIGIN).sort()).toEqual(['configured', 'first_fix', 'local_nominal']);
    expect(WALK_ORIGIN.local_nominal).toMatch(/^Indoor/);
    expect(WALK_ORIGIN.first_fix).toMatch(/^GPS/);
  });
});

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

const status: GatewayStatusDto = {
  state: 'current',
  link: 'open',
  retry_in_ms: null,
  sequence: '7',
  head: '7',
  behind: '0',
  gap: false,
  resyncing: false,
  age_ms: null,
  fault: null,
  error: null,
  counters: {
    applied: '0',
    duplicates: '0',
    conflicts: '0',
    gaps: '0',
    resnapshots: '1',
    disconnects: '0',
  },
  current: true,
  writer: false,
  can_edit: false,
};

describe('gateway labels', () => {
  it('names every replica state, and only current as current', () => {
    expect(GATEWAY_STATE_LABEL).toEqual({
      current: 'Current',
      catching_up: 'Catching up',
      resyncing: 'Resyncing',
      connecting: 'Connecting',
      reconnecting: 'Disconnected',
      wrong_site: 'Different site',
    });
  });

  it('describes position, gaps, retries and age', () => {
    expect(gatewayDetail(status)).toBe('Event 7 of 7.');
    expect(gatewayDetail({ ...status, sequence: null, age_ms: '250' })).toBe(
      'No scene yet. Last heard 0.2 s ago.',
    );
    expect(
      gatewayDetail({
        ...status,
        sequence: '3',
        head: '9',
        behind: '6',
        gap: true,
        retry_in_ms: '4000',
        age_ms: '61000',
      }),
    ).toBe('Event 3 of 9, 6 behind, events missing. Retrying in 4 s. Last heard 1 min ago.');
  });

  it('says where each pending edit stands', () => {
    expect(pendingLabel({ state: 'sending' })).toBe('Sending to the gateway');
    expect(pendingLabel({ state: 'accepted', sequence: '12' })).toBe(
      'Accepted as event 12; waiting for it to arrive',
    );
    expect(
      pendingLabel({ state: 'refused', code: 'precondition_failed', message: 'changed' }),
    ).toBe('Refused: changed (precondition failed)');
    expect(pendingLabel({ state: 'unknown', message: 'no answer' })).toBe('Unconfirmed: no answer');
  });
});
