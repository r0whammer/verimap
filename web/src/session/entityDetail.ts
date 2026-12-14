// Which entity-detail answer may be shown. An answer belongs to the view it
// was requested for: the entity, live or review, the view tick and the
// last committed sequence. After a seek, a step or an edit the previous
// answer describes a different view, so it is hidden until the new request
// answers, and stays hidden if that request fails.
import type { EntityDetailDto, U64String, ViewModeDto } from '../generated/protocol.ts';

/** The view an entity-detail request describes. */
export interface DetailView {
  readonly id: string;
  readonly mode: ViewModeDto;
  readonly tick: U64String;
  readonly sequence: U64String;
}

/** An inspect answer together with the view it was requested for. */
export interface KeyedDetail {
  readonly key: string;
  readonly detail: EntityDetailDto | null;
}

export function detailViewKey(view: DetailView): string {
  return JSON.stringify([view.id, view.mode, view.tick, view.sequence]);
}

/** Asks for `view`'s detail. A refused or failed request answers null. */
export async function requestDetail(
  inspect: (id: string) => Promise<EntityDetailDto | null>,
  view: DetailView,
): Promise<KeyedDetail> {
  const key = detailViewKey(view);
  try {
    return { key, detail: await inspect(view.id) };
  } catch {
    return { key, detail: null };
  }
}

/** The answer for exactly `view`, or null. */
export function detailFor(
  answer: KeyedDetail | null,
  view: DetailView | null,
): EntityDetailDto | null {
  if (view === null || answer?.key !== detailViewKey(view)) return null;
  return answer.detail?.entity.id === view.id ? answer.detail : null;
}
