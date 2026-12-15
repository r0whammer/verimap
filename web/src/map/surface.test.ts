import { test, expect } from 'vitest';
import { Matrix4 } from 'cesium';
import { SurfaceLayer, mesh, corrections } from './surface.ts';
const chunk = {
  id: '-1,0',
  ix: -1,
  iy: 0,
  revision: '1',
  cells: Array.from({ length: 1024 }, () => ({ known: false, height_mm: 0, occupancy_bp: 0 })),
};
test('row-major local geometry distinguishes unknown, empty and occupied', () => {
  const cells = chunk.cells.slice();
  cells[1] = { known: true, height_mm: 0, occupancy_bp: 0 };
  cells[1023] = { known: true, height_mm: -200, occupancy_bp: 1 };
  const m = mesh({ ...chunk, cells });
  expect(m.indices.length).toBe(6 * 1027);
  expect([...m.positions.slice(-3)]).toEqual([31.03, 31.97, -0.2]);
  expect(m.colors[0]).not.toBe(m.colors[16]);
});
test('unchanged chunks survive while replaced and removed primitives are destroyed', () => {
  const layer = new SurfaceLayer();
  const sync = () => {
    layer.sync(new Map([[chunk.id, chunk]]), Matrix4.IDENTITY);
  };
  sync();
  const first: unknown = layer.collection.get(0);
  sync();
  expect(layer.collection.get(0)).toBe(first);
  layer.sync(new Map([[chunk.id, { ...chunk }]]), Matrix4.IDENTITY);
  expect((first as { isDestroyed: () => boolean }).isDestroyed()).toBe(true);
  layer.sync(new Map(), Matrix4.IDENTITY);
  expect(layer.collection.length).toBe(0);
  layer.clear();
  layer.collection.destroy();
});

test('a cross-boundary correction masks later measurements until removal', () => {
  const position = { x_mm: -1000, y_mm: -1000, z_mm: 500 };
  const patch = {
    position,
    id: 'op:1',
    revision: '9007199254740993',
    closed: true,
    label: 'Patch',
    placement: 'operator_height' as const,
    vertices: [position, position, { ...position, x_mm: 1000, y_mm: 1000 }],
  };
  const annotations = new Map([
    [patch.id, patch],
    ['op:2', { ...patch, revision: '9007199254740992' }],
  ]);
  expect(corrections(new Map([['broken', { ...patch, vertices: [] }]])).size).toBe(0);
  expect(corrections(new Map([['ordinary', { ...patch, placement: 'ground_plane' }]])).size).toBe(
    0,
  );
  const grouped = corrections(annotations);
  expect(grouped.size).toBe(4);
  const cells = grouped.get(chunk.id)?.cells;
  expect(cells?.get(31)).toBe(patch);
  const updated = {
    ...chunk,
    cells: chunk.cells.map(() => ({ known: true, height_mm: 4000, occupancy_bp: 1 })),
  };
  expect(mesh(updated, cells).positions[31 * 12 + 2]).toBe(0.5);
  expect(mesh(updated).positions[31 * 12 + 2]).toBe(4);
  const layer = new SurfaceLayer();
  layer.sync(new Map(), Matrix4.IDENTITY, annotations);
  expect(layer.collection.length).toBe(4);
  layer.sync(new Map(), Matrix4.IDENTITY, annotations);
  annotations.set(patch.id, { ...patch, revision: '9007199254740994' });
  layer.sync(new Map(), Matrix4.IDENTITY, annotations);
  layer.sync(new Map([[chunk.id, updated]]), Matrix4.IDENTITY, annotations);
  layer.sync(new Map([[chunk.id, updated]]), Matrix4.IDENTITY);
  expect(layer.collection.length).toBe(1);
  layer.collection.destroy();
});
