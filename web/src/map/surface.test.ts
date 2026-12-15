import { test, expect } from 'vitest';
import { Matrix4 } from 'cesium';
import { SurfaceLayer, mesh } from './surface.ts';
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
