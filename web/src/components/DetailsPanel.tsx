import { useId, useState, type ReactNode } from 'react';
import { UI_BUILD } from '../build-info.ts';
import { degrees, metres } from '../format.ts';
import {
  PROTOCOL_VERSION,
  type FaultDto,
  type ProtocolVersion,
  type TimelineDto,
} from '../generated/protocol.ts';
import type { Pick, ViewMode } from '../map/CesiumMap.ts';
import { exportCapacity } from '../session/transfer.ts';
import type { Session } from '../session/useSession.ts';
import type { CoreStatus } from '../worker/bridge.ts';
import {
  CLASS_LABEL,
  GATEWAY_STATE_LABEL,
  WALK_ORIGIN,
  gatewayDetail,
  pendingLabel,
} from './labels.ts';
import { ObjectList } from './ObjectList.tsx';

const SITE_PAGES = [
  ['/', 'Map app'],
  ['/live.html', 'Live viewer'],
  ['/camera.html', 'Phone camera'],
  ['/pixel.html', 'WebXR depth scan'],
  ['/docs/', 'Docs'],
] as const;

export interface DetailsPanelProps {
  pointBudget: number;
  pointCount: number;
  onPointBudget: (budget: number) => void;
  layers: {
    reference: boolean;
    surface: boolean;
    tracks: boolean;
    annotations: boolean;
    truth: boolean;
    trackClass: string;
    minimum: number;
  };
  onLayers: (layers: DetailsPanelProps['layers']) => void;
  visible: Session['scene'];
  session: Session;
  selection: Pick | null;
  /** The selected object's details, or null for none. */
  selectionDetails: ReactNode;
  mode: ViewMode;
  switching: boolean;
  problems: readonly string[];
  onSelect: (pick: Pick) => void;
  onClearSelection: () => void;
  onRestartMap: () => void;
  /** Offline cache status, one sentence. */
  offline: string;
}

const FAULT_LABELS: Record<FaultDto, string> = {
  off: 'Off',
  duplicate: 'Duplicate',
  reorder: 'Reorder',
  delay: 'Delay',
  missing: 'Missing',
  malformed: 'Malformed',
  burst: 'Burst',
  missing_transform: 'Missing transform',
};

const version = (v: ProtocolVersion) => `${v.major}.${v.minor}`;

const CORE_LABEL: Record<CoreStatus['state'], string> = {
  starting: 'Starting…',
  recovering: 'Recovering…',
  ready: 'Ready',
  incompatible: 'Incompatible — reload needed',
  failed: 'Failed',
};

/** Connect form, or the gateway link, pending edits, and the explicit way
 * back to an independent local session. Gateway text renders as text. */
function SharedScene({ session, connected }: { session: Session; connected: boolean }) {
  const [token, setToken] = useState('');
  const { gateway } = session;
  if (!connected) {
    return (
      <>
        <p className="muted">
          Follow the scene of the VeriMap gateway that serves this page. Its edits are shared with
          every viewer. Without the session token the view is read-only.
        </p>
        <label className="field">
          Session token (optional)
          <input
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={token}
            onChange={(e) => {
              setToken(e.target.value.trim());
            }}
          />
        </label>
        <div className="actions">
          <button
            type="button"
            disabled={session.transferring}
            onClick={() => {
              void session.connectGateway(token);
              setToken('');
            }}
          >
            Connect to gateway
          </button>
        </div>
      </>
    );
  }
  const status = gateway?.status;
  return (
    <>
      <dl>
        <dt>Gateway</dt>
        <dd>
          <span
            className={`badge badge-gateway-${status?.state ?? 'connecting'}`}
            data-testid="gateway-status"
            data-current={status?.current === true}
            role="status"
          >
            {status ? GATEWAY_STATE_LABEL[status.state] : 'Connecting'}
          </span>
        </dd>
        {status && (
          <>
            <dt>Replica</dt>
            <dd data-testid="gateway-detail">{gatewayDetail(status)}</dd>
            <dt>Editing</dt>
            <dd data-testid="gateway-editing">
              {status.can_edit
                ? 'On. Edits go to the gateway and show as pending until it confirms them.'
                : status.writer
                  ? 'Off while the gateway is unreachable. The cached scene can still be inspected.'
                  : 'Off: read-only without the session token.'}
            </dd>
            {status.fault != null && (
              <>
                <dt>Last fault</dt>
                <dd>{status.fault}</dd>
              </>
            )}
            {status.error != null && (
              <>
                <dt>Last error</dt>
                <dd data-testid="gateway-error">{status.error}</dd>
              </>
            )}
            <dt>Counts</dt>
            <dd data-testid="gateway-counts">
              {status.counters.applied} applied, {status.counters.duplicates} duplicate,{' '}
              {status.counters.conflicts} conflicting, {status.counters.gaps} gaps,{' '}
              {status.counters.resnapshots} checkpoints, {status.counters.disconnects} disconnects
            </dd>
          </>
        )}
      </dl>
      {gateway && gateway.pending.length > 0 && (
        <>
          <h3>Pending edits</h3>
          <ul className="pending-edits" data-testid="pending-edits">
            {gateway.pending.map((p) => (
              <li key={p.id} data-state={p.state.state}>
                <span>
                  <strong>{p.summary}</strong>: {pendingLabel(p.state)}
                </span>
                {(p.state.state === 'refused' || p.state.state === 'unknown') && (
                  <button
                    type="button"
                    onClick={() => {
                      session.dismissPending(p.id);
                    }}
                  >
                    Dismiss
                  </button>
                )}
              </li>
            ))}
          </ul>
        </>
      )}
      <div className="actions">
        <button
          type="button"
          disabled={session.transferring}
          onClick={() => {
            void session.leaveGateway();
          }}
        >
          Start independent local session
        </button>
      </div>
      <p className="muted">
        Stops following the gateway and shows this browser&apos;s own session again. Changes made
        there stay in this browser and never reach the gateway.
      </p>
    </>
  );
}

/** Sidebar on wide screens, collapsible bottom sheet on narrow ones. All
 * text from the core (site name, labels, messages) is rendered as text. */
export function DetailsPanel({
  pointBudget,
  pointCount,
  onPointBudget,
  layers,
  onLayers,
  visible,
  session,
  selection,
  selectionDetails,
  mode,
  switching,
  problems,
  onSelect,
  onClearSelection,
  onRestartMap,
  offline,
}: DetailsPanelProps) {
  const [maxPoints] = useState(() =>
    matchMedia('(pointer: coarse), (max-width: 760px)').matches ? 160 : 484,
  );
  const [observations, setObservations] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const bodyId = useId();
  const { core, scene } = session;
  const connected = scene?.timeline.connected === true;
  const faulted =
    scene !== null && (scene.stats.camera_faults !== '0' || scene.stats.pose_faults !== '0');
  const toggle = (
    key: 'reference' | 'surface' | 'tracks' | 'annotations' | 'truth',
    label: string,
  ) => (
    <label className="layer-toggle">
      <input
        type="checkbox"
        checked={layers[key]}
        onChange={(e) => {
          onLayers({ ...layers, [key]: e.target.checked });
        }}
      />
      {label}
    </label>
  );
  const heading = (name: string) => `${bodyId}-${name}`;

  return (
    <aside className="panel" aria-label="Scene details" data-collapsed={collapsed}>
      <header className="panel-header">
        <div>
          <h1>VeriMap</h1>
          <p className="muted">
            {connected
              ? 'Shared scene from the gateway'
              : scene?.timeline.capture
                ? 'Recorded phone data — no live data'
                : 'Simulated sensors on a synthetic site — no live data'}
          </p>
        </div>
        <button
          type="button"
          className="sheet-toggle"
          aria-expanded={!collapsed}
          aria-controls={bodyId}
          onClick={() => {
            setCollapsed((c) => !c);
          }}
        >
          {collapsed ? 'Show details' : 'Hide details'}
        </button>
      </header>

      <div className="panel-body" id={bodyId}>
        {/* Same links as the other pages (public/site-nav.css); /docs/ is
            rendered by the LAN demo server (docs/demo-lan.md). */}
        <nav className="site-nav" aria-label="VeriMap pages">
          {SITE_PAGES.map(([href, label]) => (
            <a key={href} href={href} aria-current={href === '/' ? 'page' : undefined}>
              {label}
            </a>
          ))}
        </nav>
        {core.state === 'ready' && (
          <section aria-labelledby={heading('gateway')}>
            <h2 id={heading('gateway')}>Shared scene</h2>
            <SharedScene session={session} connected={connected} />
          </section>
        )}
        {selection !== null && (
          <section aria-labelledby={heading('selection')}>
            <div className="section-heading">
              <h2 id={heading('selection')}>Selected</h2>
              <button type="button" onClick={onClearSelection} title="Clear selection (Escape)">
                Clear
              </button>
            </div>
            {selectionDetails ?? (
              <p className="muted" data-testid="selection-title">
                <span className="mono">{selection.id}</span> is not in this view: it was removed, or
                does not exist yet at this time.
              </p>
            )}
          </section>
        )}

        {scene && (
          <section aria-label="Layers">
            <h2>Layers</h2>
            {toggle('reference', 'Reference ground')}
            {toggle('surface', 'Reconstructed surface')}
            {toggle('tracks', 'Entity tracks')}
            {toggle('annotations', 'Operator annotations')}
            {!scene.timeline.capture && toggle('truth', 'Debug truth')}
            {!scene.timeline.capture && layers.truth && (
              <p>
                Magenta rings and paths show true motion. Orange outlines the building that blocks
                detections.
              </p>
            )}
            <label className="field">
              Track class
              <select
                value={layers.trackClass}
                onChange={(e) => {
                  onLayers({ ...layers, trackClass: e.target.value });
                }}
              >
                <option value="all">All classes</option>
                {Object.entries(CLASS_LABEL).map(([key, label]) => (
                  <option key={key} value={key}>
                    {label}
                  </option>
                ))}
              </select>
            </label>
            <label className="field">
              Minimum confidence ({layers.minimum}%)
              <input
                type="range"
                min="0"
                max="100"
                value={layers.minimum}
                aria-valuetext={`${layers.minimum}%`}
                onChange={(e) => {
                  onLayers({ ...layers, minimum: e.target.valueAsNumber });
                }}
              />
            </label>
            {!scene.timeline.capture && !connected && (
              <>
                <h3>Live sensor status</h3>
                <dl>
                  <dt>Camera</dt>
                  <dd>{core.state === 'ready' ? scene.stats.detector_health : 'missing'}</dd>
                  <dt>Platform pose</dt>
                  <dd data-testid="pose-health">
                    {core.state === 'ready' ? scene.stats.pose_health : 'missing'}
                  </dd>
                </dl>
                <details>
                  <summary>Inject sensor faults</summary>
                  <p className="muted">
                    Applies on the next live tick. Export before testing. Once a fault affects a
                    report, this session can only replay locally.
                  </p>
                  {(['camera_fault', 'pose_fault'] as const).map((source) => (
                    <label key={source} className="field">
                      {source === 'camera_fault' ? 'Camera fix fault' : 'Platform pose fault'}
                      <select
                        disabled={
                          core.state !== 'ready' ||
                          scene.timeline.mode !== 'live' ||
                          session.transferring
                        }
                        value={session.faults[source]}
                        onChange={(e) => {
                          session.setFaults({ ...session.faults, [source]: e.target.value });
                        }}
                      >
                        {Object.entries(FAULT_LABELS).map(([value, label]) => (
                          <option key={value} value={value}>
                            {label}
                          </option>
                        ))}
                      </select>
                    </label>
                  ))}
                  <p data-testid="fault-counts">
                    Affected since start: {scene.stats.camera_faults} camera fixes,{' '}
                    {scene.stats.pose_faults} poses
                  </p>
                </details>
              </>
            )}
          </section>
        )}
        {visible && (
          <section aria-labelledby={heading('objects')}>
            <h2 id={heading('objects')}>Objects</h2>
            <ObjectList
              entities={visible.entities}
              annotations={visible.annotations}
              selection={selection}
              onSelect={onSelect}
            />
          </section>
        )}

        {core.state === 'ready' && scene && (
          <section aria-labelledby={heading('session')}>
            <h2 id={heading('session')}>Session</h2>
            {connected ? (
              <p>Following the gateway. This browser&apos;s own session is kept unchanged.</p>
            ) : scene.timeline.capture?.walk ? (
              <dl data-testid="walk-provenance">
                <dt>Live walk</dt>
                <dd>
                  {scene.timeline.capture.frames}{' '}
                  {scene.timeline.capture.frames === '1' ? 'phone position' : 'phone positions'}
                  {scene.timeline.capture.walk.trail_dropped !== '0' &&
                    ` (${scene.timeline.capture.walk.trail_dropped} earlier ones not kept)`}
                </dd>
                <dt>Frame</dt>
                <dd>{WALK_ORIGIN[scene.timeline.capture.walk.origin]}</dd>
                <dt>Sources</dt>
                <dd className="mono">
                  {scene.timeline.capture.walk.sources.join(', ') || 'None (poses only)'}
                </dd>
              </dl>
            ) : scene.timeline.capture ? (
              <p>Recorded phone capture ({scene.timeline.capture.frames} frames)</p>
            ) : (
              <>
                <label className="field">
                  Open phone capture
                  <input
                    type="file"
                    accept=".json,application/json"
                    onChange={(e) => {
                      const file = e.target.files?.[0];
                      e.target.value = '';
                      if (file)
                        void session.openCapture(file).then((ok) => {
                          if (ok) onClearSelection();
                        });
                    }}
                  />
                </label>
                <p className="muted">
                  Local phone-v1 JSON up to 4 MiB. Opens read-only without replacing the demo.
                </p>
              </>
            )}
            {!connected && (!scene.timeline.capture || scene.timeline.capture.walk) && (
              <>
                <label className="field">
                  Open live walk
                  <input
                    type="file"
                    accept=".txt,text/plain"
                    data-testid="open-walk"
                    onChange={(e) => {
                      const file = e.target.files?.[0];
                      e.target.value = '';
                      if (file)
                        void session.openCapture(file, true).then((ok) => {
                          if (ok) onClearSelection();
                        });
                    }}
                  />
                </label>
                <p className="muted">
                  A walk downloaded from the live viewer, up to 32 MiB. Opens read-only; it is not
                  saved in this browser.
                </p>
              </>
            )}
            {!connected && !scene.timeline.capture && (
              <>
                <label>
                  Depth preview{' '}
                  <select
                    value={pointBudget}
                    onChange={(e) => {
                      onPointBudget(Number(e.target.value));
                    }}
                  >
                    <option value={0}>Off</option>
                    <option value={64}>Sparse (64)</option>
                    <option value={maxPoints}>Dense ({maxPoints})</option>
                  </select>
                </label>
                {pointBudget > 0 && (
                  <p className="muted" data-testid="depth-count">
                    {scene.timeline.mode === 'live'
                      ? `${pointCount} of ${scene.depthPreview.length} points shown · limit ${pointBudget}`
                      : 'Depth preview is available live only'}
                  </p>
                )}
              </>
            )}
            <dl>
              {!scene.timeline.capture && !connected && (
                <>
                  <dt>Simulator</dt>
                  <dd>
                    seed {core.session.seed}, version {core.session.simulator_version}
                  </dd>
                </>
              )}
              <dt>Journal</dt>
              <dd data-testid="journal">
                {scene.timeline.journal_events} of {scene.timeline.journal_limit} events{' '}
                {connected
                  ? 'applied from the gateway (not saved in this browser)'
                  : scene.timeline.capture
                    ? '(in memory only)'
                    : '(saved in this browser)'}
              </dd>
              <dt>Detections</dt>
              <dd data-testid="ingest-stats">
                {scene.stats.received} received: {scene.stats.accepted} accepted,{' '}
                {scene.stats.unresolved} unresolved (image only), {scene.stats.poses} poses,{' '}
                {scene.stats.duplicates} duplicate, {scene.stats.late} late, {scene.stats.rejected}{' '}
                rejected
              </dd>
              {!scene.timeline.capture && !connected && (
                <>
                  <dt>Live queue peaks</dt>
                  <dd
                    data-testid="queue-stats"
                    data-input-peak={scene.stats.queue_input_peak}
                    data-normalized-peak={scene.stats.queue_normalized_peak}
                    data-dropped={scene.stats.queue_dropped}
                    data-backpressure={scene.stats.queue_backpressure}
                  >
                    Input {scene.stats.queue_input_peak}/{scene.stats.queue_input_limit}, normalized{' '}
                    {scene.stats.queue_normalized_peak}/{scene.stats.queue_normalized_limit} ·{' '}
                    {scene.stats.queue_backpressure} backpressure events,{' '}
                    {scene.stats.queue_dropped} dropped before ingestion
                  </dd>
                  <dt>Freshest live track</dt>
                  <dd>
                    {scene.stats.freshness_ticks == null
                      ? 'No track yet'
                      : `${scene.stats.freshness_ticks} ticks old`}
                  </dd>
                </>
              )}
              <dt>State hash</dt>
              <dd>
                {session.stateHash ? (
                  <span className="mono" data-testid="state-hash">
                    {session.stateHash.hash}
                  </span>
                ) : (
                  <span className="muted">not computed</span>
                )}
                {session.stateHash && (
                  <span className="muted">
                    {' '}
                    at tick {session.stateHash.tick}, event {session.stateHash.sequence}
                  </span>
                )}
              </dd>
            </dl>
            <div className="actions">
              <button type="button" onClick={session.computeStateHash}>
                Compute state hash
              </button>
            </div>
            <p className="muted">
              The hash covers the canonical scene state in this view; replaying the same journal
              gives the same hash.
            </p>
            {!scene.timeline.capture && !connected && (
              <>
                <h3>Session file</h3>
                {faulted ? (
                  <p className="warning" role="status">
                    Injected reports are saved in this browser. Demo files cannot replay them, so
                    export is unavailable for this session.
                  </p>
                ) : (
                  <ExportCapacityNote timeline={scene.timeline} />
                )}
                <div className="actions">
                  <button
                    type="button"
                    disabled={faulted}
                    onClick={() => {
                      void session.exportSession();
                    }}
                  >
                    Export live session
                  </button>
                </div>
                <p className="muted">
                  Import replaces the entire live session.{' '}
                  {faulted
                    ? 'This will discard your local run.'
                    : 'Export first to keep your work.'}{' '}
                  Maximum 32 MiB.
                </p>
                <label className="field">
                  Replay source
                  <select
                    value={observations ? 'observations' : 'events'}
                    onChange={(e) => {
                      setObservations(e.target.value === 'observations');
                    }}
                  >
                    <option value="events">Committed events</option>
                    <option value="observations">Original observations</option>
                  </select>
                </label>
                <label className="field">
                  Import session
                  <input
                    type="file"
                    accept=".verimap"
                    onChange={(e) => {
                      const file = e.target.files?.[0];
                      e.target.value = '';
                      if (file)
                        void session.importSession(file, observations).then((ok) => {
                          if (ok) onClearSelection();
                        });
                    }}
                  />
                </label>
              </>
            )}
          </section>
        )}

        <section aria-labelledby={heading('core')}>
          <h2 id={heading('core')}>Core</h2>
          <dl>
            <dt>Status</dt>
            <dd>
              <span className={`badge badge-${core.state}`} data-testid="core-status" role="status">
                {CORE_LABEL[core.state]}
              </span>
            </dd>
            <dt>Protocol</dt>
            <dd data-testid="protocol">
              UI {version(PROTOCOL_VERSION)}
              {core.state === 'ready' && ` · core ${version(core.protocol)}`}
              {core.state === 'incompatible' && ` · core ${version(core.coreProtocol)}`}
            </dd>
            <dt>Offline</dt>
            <dd data-testid="offline-status">{offline || 'Checking…'}</dd>
            <dt>Builds</dt>
            <dd className="mono">
              UI {UI_BUILD}
              {core.state === 'ready' && ` · core ${core.coreBuild}`}
            </dd>
          </dl>
          {core.state === 'recovering' && (
            <p className="muted" data-testid="recovery-progress">
              Replaying and checking the saved session: {core.done} of {core.total} events.
            </p>
          )}
          {core.state === 'failed' && (
            <>
              <p className="problem" role="alert">
                {core.reason}
              </p>
              <p className="muted">
                The writer is stopped. New changes are not saved. Reload to open the last committed
                journal. Dismissing a notice does not resume the session.
              </p>
            </>
          )}
          {core.state === 'incompatible' && (
            <p className="problem" role="alert">
              This page and its cached core are different versions. Reload to load a matching set.{' '}
              <button
                type="button"
                onClick={() => {
                  window.location.reload();
                }}
              >
                Reload
              </button>
            </p>
          )}
        </section>

        {core.state === 'ready' && (
          <section aria-labelledby={heading('site')}>
            <h2 id={heading('site')}>Site</h2>
            <dl>
              <dt>Name</dt>
              <dd data-testid="site-name">{core.site.name}</dd>
              <dt>ID</dt>
              <dd className="mono">{core.site.site_id}</dd>
              <dt>Anchor</dt>
              <dd>
                {degrees(core.site.anchor.latitude_deg)} lat,{' '}
                {degrees(core.site.anchor.longitude_deg)} lon
                <br />
                {metres(core.site.anchor.ellipsoidal_height_m * 1000)} above the WGS84 ellipsoid
              </dd>
              <dt>Extent</dt>
              <dd>
                {metres(core.site.bounds.x.max_mm - core.site.bounds.x.min_mm)} east ×{' '}
                {metres(core.site.bounds.y.max_mm - core.site.bounds.y.min_mm)} north
                <br />
                up {metres(core.site.bounds.z.min_mm)} to {metres(core.site.bounds.z.max_mm)}
              </dd>
            </dl>
          </section>
        )}

        <section aria-labelledby={heading('view')}>
          <h2 id={heading('view')}>View</h2>
          <dl>
            <dt>Mode</dt>
            <dd data-testid="view-mode">{switching ? 'Switching…' : mode.toUpperCase()}</dd>
          </dl>
          {mode === '2d' && !switching && (
            <p className="muted">2D is a flat map: heights are not shown as geometry.</p>
          )}
          {problems.length > 0 && (
            <>
              <ul className="problem" role="alert" aria-label="Renderer problems">
                {problems.map((p, i) => (
                  <li key={i}>{p}</li>
                ))}
              </ul>
              <div className="actions">
                <button type="button" onClick={onRestartMap}>
                  Restart map
                </button>
              </div>
              <p className="muted">Restarting redraws the map from the session; nothing is lost.</p>
            </>
          )}
        </section>

        <section aria-labelledby={heading('legend')}>
          <h2 id={heading('legend')}>Legend</h2>
          <p>
            Surface · {scene?.chunks.size ?? 0} chunks. Dots mark unknown cells, hollow squares
            observed empty cells, and solid squares known ground with occupancy. Lighter shades
            indicate higher surfaces. Orange squares with a labelled outline mark operator
            corrections. In 2D only the styled footprint is shown.
          </p>
          <ul className="legend">
            <li>Debug truth: magenta rings and routes, orange building outline.</li>
            <li>Reconstructed surface: observed height and occupancy cells.</li>
            <li>
              <span className="swatch swatch-track" aria-hidden="true" /> Track: detected object,
              labelled with class and ID. Colour shows class.
            </li>
            <li>
              <span className="swatch swatch-ring" aria-hidden="true" /> Ring: 1σ position
              uncertainty
            </li>
            <li>
              <span className="swatch swatch-stale" aria-hidden="true" /> Faded, with “· stale” or
              “· expired” in the label: no recent observation
            </li>
            <li>
              <span className="swatch swatch-marker" aria-hidden="true" /> Pin: operator marker
              (annotation, not sensor data)
            </li>
            <li>
              <span className="swatch swatch-grid" aria-hidden="true" /> Reference ground
              (synthetic): 10 m grid, heavier line every 50 m
            </li>
            <li>
              <span className="swatch swatch-bounds" aria-hidden="true" /> Site boundary and scene
              volume
            </li>
            <li>
              <span className="swatch swatch-anchor" aria-hidden="true" /> Anchor: scene origin (x
              east, y north, z up)
            </li>
          </ul>
          <p className="muted">
            Keys: Space plays or pauses, . steps, L returns to live, M adds a marker, Escape cancels
            or clears the selection; 2 / 3 switch view, H fits the site, N faces north. Drag to pan,
            scroll or pinch to zoom; in 3D, right-drag or two-finger drag to tilt.
          </p>
        </section>
      </div>
    </aside>
  );
}

/** How close the live session is to the size a session file can hold. */
function ExportCapacityNote({ timeline }: { timeline: TimelineDto }) {
  const { text, warning } = exportCapacity(timeline.archive_objects, timeline.archive_object_limit);
  return (
    <>
      <p data-testid="export-capacity">{text} (export limit)</p>
      {warning && (
        <p className="warning" role="status">
          {warning}
        </p>
      )}
    </>
  );
}
