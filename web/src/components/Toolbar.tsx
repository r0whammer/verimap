import type { ViewMode } from '../map/CesiumMap.ts';

export interface ToolbarProps {
  mode: ViewMode;
  switching: boolean;
  disabled: boolean;
  /** Whether scene edits are possible (live view, core ready). */
  editable: boolean;
  placing: boolean;
  undoLabel: string | null;
  onUndo: () => void;
  onMode: (mode: ViewMode) => void;
  onHome: () => void;
  onNorthUp: () => void;
  onDraw: (closed: boolean) => void;
  onCorrect: () => void;
  onAddMarker: () => void;
}

/** View and tool controls. Each is a button, so keyboard and touch work
 * alike; App also binds the shortcuts shown in each title. */
export function Toolbar({
  mode,
  switching,
  disabled,
  editable,
  placing,
  undoLabel,
  onUndo,
  onMode,
  onHome,
  onNorthUp,
  onDraw,
  onCorrect,
  onAddMarker,
}: ToolbarProps) {
  return (
    <div className="toolbar" role="toolbar" aria-label="Map view">
      <div className="segmented" role="group" aria-label="View mode">
        {(['2d', '3d'] as const).map((m) => (
          <button
            key={m}
            type="button"
            aria-pressed={mode === m}
            disabled={disabled || switching}
            onClick={() => {
              onMode(m);
            }}
            title={`${m.toUpperCase()} view (key ${m[0] ?? ''})`}
          >
            {m.toUpperCase()}
          </button>
        ))}
      </div>
      <button
        type="button"
        disabled={disabled || switching}
        onClick={onHome}
        title="Fit the site (key H)"
      >
        Home
      </button>
      <button
        type="button"
        disabled={disabled || switching || mode === '2d'}
        onClick={onNorthUp}
        title="Face north (key N); the 2D view is always north-up"
      >
        North up
      </button>
      <button type="button" disabled={disabled || !editable || placing} onClick={onCorrect}>
        Correct surface
      </button>
      {['Line', 'Polygon'].map((name) => (
        <button
          type="button"
          key={name}
          disabled={disabled || !editable || placing}
          onClick={() => {
            onDraw(name === 'Polygon');
          }}
        >
          Draw {name.toLowerCase()}
        </button>
      ))}
      <button
        type="button"
        disabled={disabled || !editable || placing}
        onClick={onAddMarker}
        title={editable ? 'Add a marker (key M)' : 'Return to live to edit'}
      >
        Add marker
      </button>
      <button
        type="button"
        disabled={disabled || !editable || placing || !undoLabel}
        onClick={onUndo}
        title="Undo the last annotation change"
      >
        {undoLabel ?? 'Undo'}
      </button>
    </div>
  );
}
