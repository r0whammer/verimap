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
import type { ChunkDto } from '../generated/protocol.ts';

// Metre-scale ENU positions stay double precision through Cesium's projection
// and high/low split. One indexed mesh per chunk, no per-cell primitives.
export function mesh(chunk: ChunkDto) {
  const positions: number[] = [],
    colors: number[] = [],
    indices: number[] = [];
  chunk.cells.forEach((cell, i) => {
    const x = i % 32,
      y = Math.floor(i / 32),
      z = cell.height_mm / 1000;
    const light = Math.round(45 * Math.tanh(z / 6));
    const color = !cell.known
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
    if (!cell.known) rect(0.35, 0.35, 0.65, 0.65);
    else if (cell.occupancy_bp === 0) {
      rect(0.05, 0.05, 0.95, 0.22);
      rect(0.05, 0.78, 0.95, 0.95);
      rect(0.05, 0.22, 0.22, 0.78);
      rect(0.78, 0.22, 0.95, 0.78);
    } else rect(0.03, 0.03, 0.97, 0.97);
  });
  return {
    positions: new Float64Array(positions),
    colors: new Uint8Array(colors),
    indices: new Uint16Array(indices),
  };
}

function primitive(chunk: ChunkDto, frame: Matrix4) {
  const { positions, colors, indices } = mesh(chunk);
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

export class SurfaceLayer {
  readonly collection = new PrimitiveCollection();
  readonly #chunks = new Map<string, { dto: ChunkDto; draw: Primitive }>();
  clear() {
    this.collection.removeAll();
    this.#chunks.clear();
  }
  sync(chunks: ReadonlyMap<string, ChunkDto>, frame: Matrix4) {
    for (const [id, g] of this.#chunks) {
      if (chunks.get(id) !== g.dto) {
        this.collection.remove(g.draw); // collection owns and destroys its primitives
        this.#chunks.delete(id);
      }
    }
    for (const [id, dto] of chunks) {
      if (!this.#chunks.has(id))
        this.#chunks.set(id, { dto, draw: this.collection.add(primitive(dto, frame)) });
    }
  }
}
