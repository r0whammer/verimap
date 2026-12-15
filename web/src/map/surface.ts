import {
  BoundingSphere,
  Cartesian3,
  ComponentDatatype,
  Geometry,
  GeometryAttribute,
  GeometryAttributes,
  GeometryInstance,
  Matrix4,
  PerInstanceColorAppearance,
  Primitive,
  PrimitiveCollection,
  PrimitiveType,
} from 'cesium';
import type { AnnotationDto, ChunkDto } from '../generated/protocol.ts';

// Metre-scale ENU positions stay double precision through Cesium's projection
// and high/low split. One indexed mesh per chunk, no per-cell primitives.
export function mesh(chunk: ChunkDto, patches: ReadonlyMap<number, AnnotationDto> = new Map()) {
  const positions: number[] = [],
    colors: number[] = [],
    indices: number[] = [];
  for (let i = 0; i < 1024; i++) {
    const patch = patches.get(i);
    const cell = patch
      ? { height_mm: patch.position.z_mm, known: true, occupancy_bp: 0 }
      : chunk.cells[i];
    if (!cell) continue;
    const x = i % 32,
      y = Math.floor(i / 32),
      z = cell.height_mm / 1000;
    const light = Math.round(45 * Math.tanh(z / 6));
    const color = patch
      ? [247, 155 + light, 48]
      : !cell.known
        ? [150, 157, 168]
        : cell.occupancy_bp === 0
          ? [55 + light, 160 + light, 195 + light]
          : [67 + light, 180 + light, 102 + light];
    function rect(left: number, bottom: number, right: number, top: number) {
      const n = positions.length / 3;
      for (const [dx, dy] of [
        [left, bottom],
        [right, bottom],
        [right, top],
        [left, top],
      ] as const) {
        positions.push(x + dx, y + dy, z);
        colors.push(...color, 255);
      }
      indices.push(n, n + 1, n + 2, n, n + 2, n + 3);
    }
    if (patch) rect(0.05, 0.05, 0.95, 0.95);
    else if (!cell.known) rect(0.35, 0.35, 0.65, 0.65);
    else if (cell.occupancy_bp === 0) {
      rect(0.05, 0.05, 0.95, 0.22);
      rect(0.05, 0.78, 0.95, 0.95);
      rect(0.05, 0.22, 0.22, 0.78);
      rect(0.78, 0.22, 0.95, 0.78);
    } else rect(0.03, 0.03, 0.97, 0.97);
  }
  return {
    positions: new Float64Array(positions),
    colors: new Uint8Array(colors),
    indices: new Uint16Array(indices),
  };
}

function primitive(chunk: ChunkDto, frame: Matrix4, patches: Map<number, AnnotationDto>) {
  const { positions, colors, indices } = mesh(chunk, patches);
  const attributes = new GeometryAttributes();
  attributes.position = new GeometryAttribute({
    componentDatatype: ComponentDatatype.DOUBLE,
    componentsPerAttribute: 3,
    values: positions,
  });
  attributes.color = new GeometryAttribute({
    componentDatatype: ComponentDatatype.UNSIGNED_BYTE,
    componentsPerAttribute: 4,
    normalize: true,
    values: colors,
  });
  const geometry = new Geometry({
    attributes,
    indices,
    primitiveType: PrimitiveType.TRIANGLES,
    boundingSphere: BoundingSphere.fromVertices(positions),
  });
  return new Primitive({
    geometryInstances: new GeometryInstance({
      geometry,
      id: chunk.id,
      modelMatrix: Matrix4.multiplyByTranslation(
        frame,
        new Cartesian3(chunk.ix * 32, chunk.iy * 32, 0),
        new Matrix4(),
      ),
    }),
    appearance: new PerInstanceColorAppearance({ flat: true, translucent: false }),
    asynchronous: false,
    allowPicking: false,
  });
}

// Rasterize the cell-aligned footprint supplied by Rust. Only the mesh
// is composited. The original DTO remains available on deletion or replay.
export function corrections(annotations: ReadonlyMap<string, AnnotationDto>) {
  const result = new Map<string, { ix: number; iy: number; cells: Map<number, AnnotationDto> }>();
  for (const a of annotations.values()) {
    if (a.placement !== 'operator_height') continue;
    const opposite = a.vertices[2];
    if (!opposite) continue;
    for (let y = a.position.y_mm / 1000; y < opposite.y_mm / 1000; y++) {
      for (let x = a.position.x_mm / 1000; x < opposite.x_mm / 1000; x++) {
        const ix = Math.floor(x / 32),
          iy = Math.floor(y / 32),
          key = String(ix) + ',' + String(iy);
        const group = result.get(key) ?? { ix, iy, cells: new Map<number, AnnotationDto>() };
        result.set(key, group);
        const index = (y - iy * 32) * 32 + x - ix * 32;
        const old = group.cells.get(index);
        if (!old || BigInt(old.revision) < BigInt(a.revision)) group.cells.set(index, a);
      }
    }
  }
  return result;
}

export class SurfaceLayer {
  readonly collection = new PrimitiveCollection();
  readonly #chunks = new Map<
    string,
    { dto: ChunkDto | undefined; patches: Map<number, AnnotationDto>; draw: Primitive }
  >();
  clear() {
    this.collection.removeAll();
    this.#chunks.clear();
  }
  sync(
    chunks: ReadonlyMap<string, ChunkDto>,
    frame: Matrix4,
    annotations: ReadonlyMap<string, AnnotationDto> = new Map(),
  ) {
    const groups = corrections(annotations);
    for (const [id, g] of this.#chunks) {
      const next = groups.get(id)?.cells;
      if (
        chunks.get(id) !== g.dto ||
        g.patches.size !== (next?.size ?? 0) ||
        [...g.patches].some(([i, a]) => next?.get(i) !== a)
      ) {
        this.collection.remove(g.draw);
        this.#chunks.delete(id);
      }
    }
    const sources = new Map(chunks);
    for (const [id, { ix, iy }] of groups) {
      if (!sources.has(id)) sources.set(id, { id, ix, iy, revision: '0', cells: [] });
    }
    for (const [id, source] of sources) {
      if (this.#chunks.has(id)) continue;
      const dto = chunks.get(id),
        group = groups.get(id);
      const patches = group?.cells ?? new Map<number, AnnotationDto>();
      this.#chunks.set(id, {
        dto,
        patches,
        draw: this.collection.add(primitive(source, frame, patches)),
      });
    }
  }
}
