import { describe, expect, it } from 'vitest';
import type { AnnotationDto, EntityDto, SceneUpdateDto } from '../generated/protocol.ts';
import { previewPoints, applyUpdate, replacingUpdate } from './model.ts';

function entity(id: string, x_mm: number): EntityDto {
  return {
    id,
    class: 'vehicle',
    position: { x_mm, y_mm: 0, z_mm: 0 },
    sigma_mm: 1500,
    confidence_bp: 9000,
    freshness: 'active',
    last_observed_tick: '1',
    revision: '1',
    source: { source_id: 'sim-detector-1', sequence: '1' },
  };
}

function marker(id: string, label: string): AnnotationDto {
  return {
    id,
    label,
    position: { x_mm: 0, y_mm: 0, z_mm: 0 },
    vertices: [],
    closed: false,
    placement: 'ground_plane',
    revision: '2',
  };
}

function update(partial: Partial<SceneUpdateDto>): SceneUpdateDto {
  return {
    replace: false,
    timeline: {
      mode: 'live',
      tick: '1',
      sequence: '1',
      live_tick: '1',
      live_sequence: '1',
      journal_events: '1',
      journal_limit: '10',
      archive_objects: '0',
      archive_object_limit: '4096',
    },
    stats: {
      queue_input_limit: 16,
      queue_input_peak: 0,
      queue_normalized_limit: 4,
      queue_normalized_peak: 0,
      queue_backpressure: 0,
      queue_dropped: 0,
      freshness_ticks: null,
      received: '0',
      unresolved: '0',
      accepted: '0',
      rejected: '0',
      duplicates: '0',
      late: '0',
      pose_health: 'healthy',
      camera_faults: '0',
      pose_faults: '0',
      detector_health: 'healthy',
      poses: '0',
    },
    entities: [],
    removed_entities: [],
    annotations: [],
    removed_annotations: [],
    chunks: [],
    removed_chunks: [],
    problem: null,
    ...partial,
  };
}

describe('applyUpdate', () => {
  it('retains only the latest transient batch and clears it on review', () => {
    const batch = Array.from({ length: 484 }, (_, x_mm) => ({ x_mm, y_mm: 0, z_mm: 0 }));
    const live = applyUpdate(null, update({ depth_preview: batch }));
    expect(applyUpdate(live, update({})).depthPreview).toBe(batch);
    expect(applyUpdate(live, update({ replace: true })).depthPreview).toEqual([]);
    expect(applyUpdate(live, update({ depth_preview: [] })).depthPreview).toEqual([]);
    expect(previewPoints(batch, 0)).toEqual([]);
    expect(previewPoints(batch, 484)).toBe(batch);
    for (const cap of [64, 160]) {
      const points = previewPoints(batch, cap);
      expect(new Set(points).size).toBe(cap);
      expect(points.at(-1)?.x_mm).toBeGreaterThan(475);
    }
  });
  it('upserts and removes by ID', () => {
    let s = applyUpdate(null, update({ replace: true, entities: [entity('trk:1', 0)] }));
    s = applyUpdate(s, update({ entities: [entity('trk:1', 5), entity('trk:2', 9)] }));
    expect([...s.entities.keys()]).toEqual(['trk:1', 'trk:2']);
    expect(s.entities.get('trk:1')?.position.x_mm).toBe(5);
    s = applyUpdate(
      s,
      update({ removed_entities: ['trk:1'], annotations: [marker('op:1', 'Gate')] }),
    );
    expect([...s.entities.keys()]).toEqual(['trk:2']);
    expect(s.annotations.get('op:1')?.label).toBe('Gate');
    s = applyUpdate(s, update({ removed_annotations: ['op:1'] }));
    expect(s.annotations.size).toBe(0);
  });

  it('replace discards everything not in the update', () => {
    let s = applyUpdate(null, update({ entities: [entity('trk:1', 0)] }));
    s = applyUpdate(s, update({ replace: true, annotations: [marker('op:1', 'A')] }));
    expect(s.entities.size).toBe(0);
    expect(s.annotations.size).toBe(1);
  });

  it('never mutates the previous snapshot', () => {
    const a = applyUpdate(null, update({ entities: [entity('trk:1', 0)] }));
    const b = applyUpdate(a, update({ removed_entities: ['trk:1'] }));
    expect(a.entities.size).toBe(1);
    expect(b.entities.size).toBe(0);
  });

  it('replacingUpdate recreates the snapshot', () => {
    const a = applyUpdate(
      null,
      update({ entities: [entity('trk:1', 3)], annotations: [marker('op:1', 'A')] }),
    );
    const b = applyUpdate(
      applyUpdate(null, update({ entities: [entity('x:9', 1)] })),
      replacingUpdate(a),
    );
    expect(b).toEqual(a);
    expect(replacingUpdate(a).problem).toBeNull();
  });

  it('keeps a problem from the update and clears it when the next one omits it', () => {
    const problem = { code: 'journal_full' as const, message: 'full' };
    const s = applyUpdate(null, update({ problem }));
    expect(s.problem).toEqual(problem);
    const next = applyUpdate(s, update({}));
    expect(next.problem).toBeNull();
  });
});
