import { sceneTime } from '../format.ts';
import type { GatewayStatusDto, TimelineDto, U64String } from '../generated/protocol.ts';
import { SPEEDS, type Speed } from '../session/useSession.ts';
import { GATEWAY_STATE_LABEL } from './labels.ts';

export interface TimelineProps {
  timeline: TimelineDto | null;
  tickMs: number;
  playing: boolean;
  speed: Speed;
  onPlay: () => void;
  onPause: () => void;
  onStep: () => void;
  onSpeed: (speed: Speed) => void;
  onScrub: (tick: U64String) => void;
  onLive: () => void;
  onCloseCapture: () => void;
  /** The core is not accepting commands (starting, recovering, or failed). */
  frozen?: boolean;
  /** The gateway link, while the view follows one. */
  gateway?: GatewayStatusDto | null;
}

/** A tick as a slider position, or null beyond what a slider can hold. */
function sliderValue(tick: U64String): number | null {
  const n = Number(tick);
  return Number.isSafeInteger(n) ? n : null;
}

/** Play/pause, step, speed, scrubber, and return-to-live. Reviewing history
 * never changes the live session; the core refuses edits while reviewing. */
export function Timeline({
  timeline,
  tickMs,
  playing,
  speed,
  onPlay,
  onPause,
  onStep,
  onSpeed,
  onScrub,
  onLive,
  onCloseCapture,
  frozen = false,
  gateway = null,
}: TimelineProps) {
  // A gateway replica has no local timeline: it shows the gateway's scene.
  const connected = timeline?.connected === true;
  const disabled = timeline === null || frozen || connected;
  const reviewing = timeline?.mode === 'review';
  // A recorded capture is always a read-only journal prefix; its end stands in for live.
  const capture = timeline?.capture != null;
  const walk = timeline?.capture?.walk != null;
  const atLive = timeline !== null && timeline.tick === timeline.live_tick;
  const value = timeline ? sliderValue(timeline.tick) : null;
  const max = timeline ? sliderValue(timeline.live_tick) : null;

  return (
    <div className="timeline" role="group" aria-label="Timeline">
      <div className="timeline-row">
        <button
          type="button"
          disabled={disabled || (reviewing && atLive && !capture)}
          onClick={playing ? onPause : onPlay}
          title={playing ? 'Pause (Space)' : 'Play (Space)'}
        >
          {playing ? 'Pause' : 'Play'}
        </button>
        <button
          type="button"
          disabled={disabled || playing || (reviewing && atLive)}
          onClick={onStep}
          title="Forward one tick (.)"
        >
          Step
        </button>
        <label className="speed">
          <span className="visually-hidden">Playback speed</span>
          <select
            value={speed}
            disabled={disabled}
            onChange={(e) => {
              const s = SPEEDS.find((v) => String(v) === e.target.value);
              if (s !== undefined) onSpeed(s);
            }}
          >
            {SPEEDS.map((s) => (
              <option key={s} value={s}>
                {s}×
              </option>
            ))}
          </select>
        </label>
        {connected ? (
          // Green only when current; any gap, lag or disconnect says so in words.
          <span
            className={`mode-badge mode-gateway-${gateway?.current === true ? 'current' : 'stale'}`}
            data-testid="timeline-mode"
            data-current={gateway?.current === true}
          >
            Gateway: {gateway ? GATEWAY_STATE_LABEL[gateway.state] : 'Connecting'}
          </span>
        ) : (
          <span
            className={`mode-badge mode-${capture ? 'capture' : (timeline?.mode ?? 'live')}`}
            data-testid="timeline-mode"
          >
            {walk
              ? 'Live walk'
              : capture
                ? 'Phone capture'
                : reviewing
                  ? 'Reviewing history'
                  : 'Live'}
          </span>
        )}
        {reviewing && (
          <button
            type="button"
            disabled={frozen}
            onClick={onLive}
            title={capture ? 'Show the end of the capture (L)' : 'Return to the live session (L)'}
          >
            {capture ? 'Capture end' : 'Return to live'}
          </button>
        )}
      </div>
      <div className="timeline-row">
        <input
          type="range"
          className="scrubber"
          aria-label="Scene time"
          aria-valuetext={
            timeline ? `${sceneTime(timeline.tick, tickMs)}, tick ${timeline.tick}` : ''
          }
          min={0}
          max={max ?? 0}
          step={1}
          value={value ?? 0}
          disabled={disabled || value === null || max === null || max === 0}
          onChange={(e) => {
            onScrub(e.target.value);
          }}
        />
        <output className="time" data-testid="scene-time" data-tick={timeline?.tick}>
          {timeline ? sceneTime(timeline.tick, tickMs) : '–'}
          {reviewing && <span className="muted"> / {sceneTime(timeline.live_tick, tickMs)}</span>}
        </output>
      </div>
      {timeline?.capture ? (
        <div className="capture-banner" data-testid="capture-banner">
          <p role="status">
            <strong>
              {timeline.capture.known_cells} observed{' '}
              {timeline.capture.known_cells === '1' ? 'cell' : 'cells'}
            </strong>{' '}
            {walk
              ? 'in the walk’s own frame, drawn at this site’s anchor. Cyan line and dot mark the phone.'
              : 'at local origin, no surveyed or GPS alignment. Cyan dot marks camera.'}
          </p>
          <button type="button" disabled={frozen} onClick={onCloseCapture}>
            Back to demo session
          </button>
        </div>
      ) : (
        reviewing && (
          <p className="muted timeline-note">
            Read-only replay of the journal. The live session is paused until you return to live.
          </p>
        )
      )}
    </div>
  );
}
