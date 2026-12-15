import { useId } from 'react';
import type { PathTargetDto } from '../generated/protocol.ts';
import { metres1 } from '../format.ts';

export interface PathDraft {
  kind: 'path';
  target: PathTargetDto | null;
  label: string;
  closed: boolean;
  vertices: { x_m: number; y_m: number }[];
  selected: number | null;
  missed: boolean;
}

export type Placing =
  | PathDraft
  | {
      readonly kind: 'add';
      readonly point: { x_m: number; y_m: number } | null;
      readonly label: string;
      readonly missed: boolean;
    }
  | {
      readonly kind: 'move';
      readonly id: string;
      readonly label: string;
      readonly point: { x_m: number; y_m: number } | null;
      readonly missed: boolean;
    };

export interface PlacementBarProps {
  placing: Placing;
  busy: boolean;
  onPoint: (point: { x_m: number; y_m: number }) => void;
  onPath: (draft: PathDraft) => void;
  onLabel: (label: string) => void;
  onConfirm: () => void;
  onCancel: () => void;
}

/** Instructions and explicit confirm/cancel while editing annotations. Taps on
 * the map choose the point; nothing is committed until Confirm. */
export function PlacementBar({
  placing,
  busy,
  onPoint,
  onPath,
  onLabel,
  onConfirm,
  onCancel,
}: PlacementBarProps) {
  const labelId = useId();
  if (placing.kind === 'path') {
    const { vertices, selected, closed, label, missed } = placing;
    const name = closed ? 'polygon' : 'line';
    return (
      <section className="placement" aria-label={placing.target ? 'Edit vertices' : 'Draw ' + name}>
        <p aria-live="polite">
          {name} - {vertices.length} vertices - Ground plane (height 0 m).{' '}
          {missed
            ? 'Pick missed. Enter coordinates on the ground plane or tap inside the site.'
            : selected !== null
              ? 'Tap to move vertex ' + String(selected + 1) + '.'
              : vertices.length === 256
                ? 'Vertex limit reached.'
                : 'Tap to add a vertex.'}
        </p>
        <details>
          <summary>Enter ground-plane coordinates</summary>
          <form
            className="placement-row"
            onSubmit={(e) => {
              e.preventDefault();
              const data = new FormData(e.currentTarget);
              onPoint({ x_m: Number(data.get('east')), y_m: Number(data.get('north')) });
            }}
          >
            <input
              type="number"
              name="east"
              aria-label="East in metres"
              placeholder="East (m)"
              step="0.001"
              required
            />
            <input
              type="number"
              name="north"
              aria-label="North in metres"
              placeholder="North (m)"
              step="0.001"
              required
            />
            <button disabled={busy || (vertices.length === 256 && selected === null)}>
              Set vertex
            </button>
          </form>
        </details>
        <div className="placement-row">
          <select
            aria-label="Vertex"
            value={selected ?? ''}
            onChange={(e) => {
              onPath({
                ...placing,
                selected: e.target.value === '' ? null : Number(e.target.value),
              });
            }}
          >
            <option value="">Append</option>
            {vertices.map((v, i) => (
              <option key={i} value={i}>
                Vertex {i + 1} ({metres1(v.x_m * 1000)} E, {metres1(v.y_m * 1000)} N)
              </option>
            ))}
          </select>
          <button
            disabled={busy || selected === null}
            onClick={() => {
              onPath({
                ...placing,
                selected: null,
                vertices: vertices.filter((_, i) => i !== selected),
              });
            }}
          >
            Remove vertex
          </button>
          <input
            type="text"
            aria-label="Path label"
            maxLength={128}
            value={label}
            onChange={(e) => {
              onPath({ ...placing, label: e.target.value });
            }}
          />
          <button
            type="button"
            className="primary"
            disabled={busy || !label.trim() || vertices.length < (closed ? 3 : 2)}
            onClick={onConfirm}
          >
            Confirm
          </button>
          <button disabled={busy} onClick={onCancel}>
            Cancel
          </button>
        </div>
      </section>
    );
  }
  const { point } = placing;
  const title = placing.kind === 'add' ? 'Add marker' : `Move “${placing.label}”`;
  return (
    <section className="placement" aria-label={title}>
      <p>
        <strong>{title}:</strong>{' '}
        {point
          ? `${metres1(point.x_m * 1000)} east, ${metres1(point.y_m * 1000)} north, on the ground plane (height 0 m). Tap again to adjust.`
          : 'tap or click the map to choose a point on the ground plane (height 0 m).'}
      </p>
      {placing.missed && (
        <p className="problem" role="alert">
          That point is not on the ground plane. Tap the ground inside the site.
        </p>
      )}
      <div className="placement-row">
        {placing.kind === 'add' && (
          <>
            <label htmlFor={labelId} className="visually-hidden">
              Marker label
            </label>
            <input
              id={labelId}
              type="text"
              value={placing.label}
              maxLength={128}
              placeholder="Marker label"
              onChange={(e) => {
                onLabel(e.target.value);
              }}
            />
          </>
        )}
        <button
          type="button"
          className="primary"
          disabled={busy || point === null || placing.label.trim() === ''}
          onClick={onConfirm}
        >
          Confirm
        </button>
        <button type="button" onClick={onCancel} title="Cancel (Escape)">
          Cancel
        </button>
      </div>
    </section>
  );
}
