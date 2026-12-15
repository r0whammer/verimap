// The UI's copy of what the core's view shows, rebuilt from the core's
// scene updates. It makes no domain decisions: the core says what changed,
// and this applies it (replace everything, or upsert/remove by ID).
import type {
  AnnotationDto,
  ChunkDto,
  EntityDto,
  IngestStatsDto,
  ProblemDto,
  PointMmDto,
  SceneUpdateDto,
  TimelineDto,
} from '../generated/protocol.ts';

export interface SceneSnapshot {
  readonly depthPreview: readonly PointMmDto[];
  readonly entities: ReadonlyMap<string, EntityDto>;
  readonly annotations: ReadonlyMap<string, AnnotationDto>;
  readonly chunks: ReadonlyMap<string, ChunkDto>;
  readonly timeline: TimelineDto;
  readonly stats: IngestStatsDto;
  /** Set when the latest request stopped early; cleared by the next one. */
  readonly problem: ProblemDto | null;
}

function merged<T extends { id: string }>(
  previous: ReadonlyMap<string, T> | undefined,
  replace: boolean,
  upserts: readonly T[],
  removed: readonly string[],
): ReadonlyMap<string, T> {
  const next = new Map(replace ? [] : previous);
  for (const id of removed) next.delete(id);
  for (const item of upserts) next.set(item.id, item);
  return next;
}

/** The snapshot after `update`. `previous` is only read. */
export function applyUpdate(previous: SceneSnapshot | null, update: SceneUpdateDto): SceneSnapshot {
  const replace = update.replace || previous === null;
  return {
    depthPreview: update.depth_preview ?? (replace ? [] : previous.depthPreview),
    entities: merged(previous?.entities, replace, update.entities, update.removed_entities),
    annotations: merged(
      previous?.annotations,
      replace,
      update.annotations,
      update.removed_annotations,
    ),
    chunks: merged(previous?.chunks, replace, update.chunks, update.removed_chunks),
    timeline: update.timeline,
    stats: update.stats,
    problem: update.problem ?? null,
  };
}

/** A replacing update that recreates `snapshot`, for a renderer that
 * starts (or restarts) after the scene already has content. */
export function replacingUpdate(snapshot: SceneSnapshot): SceneUpdateDto {
  return {
    replace: true,
    depth_preview: [...snapshot.depthPreview],
    timeline: snapshot.timeline,
    stats: snapshot.stats,
    entities: [...snapshot.entities.values()],
    removed_entities: [],
    annotations: [...snapshot.annotations.values()],
    removed_annotations: [],
    chunks: [...snapshot.chunks.values()],
    removed_chunks: [],
    problem: snapshot.problem,
  };
}

/** Uniformly subsample the latest batch in O(budget), without changing scene data. */
export function previewPoints(points: readonly PointMmDto[], budget: number) {
  if (budget <= 0) return [];
  if (points.length <= budget) return points;
  const result: PointMmDto[] = [];
  for (let i = 0; i < budget; i++) {
    const index = Math.floor(((i + 0.5) * points.length) / budget);
    result.push(...points.slice(index, index + 1));
  }
  return result;
}
