import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { DetailsPanel } from './components/DetailsPanel.tsx';
import { PlacementBar, type Placing } from './components/PlacementBar.tsx';
import { EntityDetails, MarkerDetails } from './components/SelectionDetails.tsx';
import { Timeline } from './components/Timeline.tsx';
import { Toolbar } from './components/Toolbar.tsx';
import type { CesiumMap, Pick, ViewMode } from './map/CesiumMap.ts';
import { MapView } from './map/MapView.tsx';
import type { OfflineShell } from './offline/shell.ts';
import { previewPoints } from './scene/model.ts';
import { useEntityDetail, useSession, type Created } from './session/useSession.ts';

const MAX_PROBLEMS = 5;
const DEFAULT_MARKER_LABEL = 'Marker';

function typingIn(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    target.closest('input, textarea, select, [contenteditable]') !== null
  );
}

export function App({ offline }: { offline: OfflineShell }) {
  const session = useSession();
  const shell = useSyncExternalStore(offline.subscribe, offline.getSnapshot);
  const { core, scene } = session;
  const [map, setMap] = useState<CesiumMap | null>(null);
  const [pointBudget, setPointBudget] = useState(0);
  const batch = scene?.depthPreview;
  const points = useMemo(() => previewPoints(batch ?? [], pointBudget), [batch, pointBudget]);
  const [layers, setLayers] = useState({
    reference: true,
    surface: true,
    tracks: true,
    annotations: true,
    truth: false,
    trackClass: 'all',
    minimum: 0,
  });
  // Keep the authoritative snapshot intact for playback, inspection and edits.
  const visible = useMemo(() => {
    if (!scene) return null;
    const entities = layers.tracks
      ? new Map(
          [...scene.entities].filter(
            ([, entity]) =>
              (layers.trackClass === 'all' || entity.class === layers.trackClass) &&
              entity.confidence_bp >= layers.minimum * 100,
          ),
        )
      : new Map<string, never>();
    return {
      ...scene,
      entities,
      annotations: layers.annotations ? scene.annotations : new Map<string, never>(),
    };
  }, [layers, scene]);
  const [mapKey, setMapKey] = useState(0);
  const [mode, setMode] = useState<ViewMode>('3d');
  const [switching, setSwitching] = useState(false);
  const [problems, setProblems] = useState<readonly string[]>([]);
  const [selection, setSelection] = useState<Pick | null>(null);
  const [placingState, setPlacing] = useState<Placing | null>(null);
  const [busy, setBusy] = useState(false);
  const site = core.state === 'ready' ? core.site : null;
  const controlsDisabled = map === null || site === null;
  const live = scene?.timeline.mode === 'live';
  // Following a gateway: edits go to it, and only while it is reachable
  // with a token. Never edited locally in the meantime (no second writer).
  const connected = scene?.timeline.connected === true;
  const gatewayStatus = session.gateway?.status ?? null;
  const editable =
    core.state === 'ready' && live && (!connected || gatewayStatus?.can_edit === true);
  // Placement only makes sense while editing is possible, and a move only
  // while its marker exists.
  const placing =
    editable &&
    placingState !== null &&
    (placingState.kind === 'path' || placingState.kind === 'correction'
      ? !placingState.target || scene.annotations.has(placingState.target.id)
      : placingState.kind === 'add' || scene.annotations.has(placingState.id))
      ? placingState
      : null;
  const detail = useEntityDetail(session, selection?.kind === 'entity' ? selection.id : null);

  const onModeChange = useCallback((m: ViewMode) => {
    setMode(m);
    setSwitching(false);
  }, []);
  const onRendererProblem = useCallback((message: string) => {
    setProblems((p) => [...p.slice(1 - MAX_PROBLEMS), message]);
  }, []);
  const onPlace = useCallback((point: { x_m: number; y_m: number } | null) => {
    setPlacing((p) => {
      if (!p || !point) return p && { ...p, missed: true };
      if (p.kind !== 'path') return { ...p, point, missed: false };
      const vertices =
        p.selected === null
          ? p.vertices.length < 256
            ? [...p.vertices, point]
            : p.vertices
          : p.vertices.map((v, i) => (i === p.selected ? point : v));
      return { ...p, vertices, missed: false };
    });
  }, []);
  const requestMode = useCallback(
    (m: ViewMode) => {
      if (map?.setMode(m)) setSwitching(true);
    },
    [map],
  );
  const startAdd = useCallback(() => {
    setPlacing({ kind: 'add', point: null, label: DEFAULT_MARKER_LABEL, missed: false });
  }, []);
  const restartMap = useCallback(() => {
    setProblems([]);
    setMapKey((k) => k + 1);
  }, []);

  const run = async <T,>(action: () => Promise<T>): Promise<T> => {
    setBusy(true);
    try {
      return await action();
    } finally {
      setBusy(false);
    }
  };

  // A pending gateway edit has no ID yet: close the tool, select nothing.
  const finishPlacement = (result: Created) => {
    if (result === null) return;
    setPlacing(null);
    if (result.id !== null) setSelection({ kind: 'annotation', id: result.id });
  };

  const confirmPlacement = async () => {
    const p = placing;
    if (p?.kind === 'correction') {
      const point = p.point;
      if (!point || p.missed || !p.height) return;
      const result = await run(() =>
        session.putGeometry({
          type: 'put_correction',
          target: p.target,
          at: { ...point, z_m: Number(p.height) },
        }),
      );
      finishPlacement(result);
      return;
    }
    if (p?.kind === 'path') {
      const result = await run(() =>
        session.putGeometry({
          type: 'put_path',
          target: p.target,
          label: p.label.trim(),
          closed: p.closed,
          placement: 'ground_plane',
          vertices: p.vertices.map((v) => ({ ...v, z_m: 0 })),
        }),
      );
      finishPlacement(result);
      return;
    }
    if (!p?.point || !scene) return;
    const at = {
      placement: 'ground_plane' as const,
      position: { x_m: p.point.x_m, y_m: p.point.y_m, z_m: 0 },
    };
    if (p.kind === 'add') {
      finishPlacement(await run(() => session.addMarker(p.label.trim(), at)));
    } else {
      const marker = scene.annotations.get(p.id);
      if (!marker) return;
      const ok = await run(() => session.editMarker(marker.id, marker.revision, { at }));
      if (ok) setPlacing(null);
    }
  };

  const { playing, play, pause, step, goLive } = session;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (session.transferring || e.altKey || e.ctrlKey || e.metaKey) return;
      if (e.key === 'Escape') {
        if (placing) setPlacing(null);
        else setSelection(null);
        return;
      }
      if (e.repeat || typingIn(e.target)) return;
      const key = e.key.toLowerCase();
      if (key === ' ') {
        // Space on a focused button presses that button instead.
        if (e.target instanceof HTMLButtonElement || core.state !== 'ready') return;
        e.preventDefault();
        if (playing) pause();
        else play();
      } else if (core.state === 'ready' && key === '.') step();
      else if (core.state === 'ready' && key === 'l') goLive();
      else if (editable && !placing && key === 'm') startAdd();
      else if (controlsDisabled) return;
      else if (key === '2') requestMode('2d');
      else if (key === '3') requestMode('3d');
      else if (key === 'h') map.fitSite();
      else if (key === 'n') map.northUp();
    };
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('keydown', onKey);
    };
  }, [
    controlsDisabled,
    session.transferring,
    map,
    requestMode,
    placing,
    playing,
    play,
    pause,
    step,
    goLive,
    editable,
    startAdd,
    core.state,
  ]);

  let selectionDetails = null;
  if (selection && scene && core.state === 'ready') {
    const center = () => {
      map?.centerOn(selection);
    };
    if (selection.kind === 'entity') {
      const entity = scene.entities.get(selection.id);
      if (entity) {
        selectionDetails = (
          <EntityDetails
            entity={entity}
            detail={detail}
            session={core.session}
            now={scene.timeline.tick}
            editable={editable && !busy && !connected}
            onCenter={center}
            onRemove={() => {
              void run(() => session.removeEntity(entity.id, entity.revision));
            }}
          />
        );
      }
    } else {
      const marker = scene.annotations.get(selection.id);
      if (marker) {
        selectionDetails = (
          <MarkerDetails
            key={`${marker.id}@${marker.revision}`}
            marker={marker}
            editable={editable && !placing}
            busy={busy}
            onRename={(label) => {
              void run(() => session.editMarker(marker.id, marker.revision, { label }));
            }}
            onCenter={center}
            onMove={() => {
              if (marker.placement === 'operator_height') {
                setPlacing({
                  kind: 'correction',
                  target: { id: marker.id, base_revision: marker.revision },
                  point: { x_m: marker.position.x_mm / 1000, y_m: marker.position.y_mm / 1000 },
                  height: String(marker.position.z_mm / 1000),
                  missed: false,
                });
                return;
              }
              if (marker.vertices.length) {
                setPlacing({
                  kind: 'path',
                  target: { id: marker.id, base_revision: marker.revision },
                  closed: marker.closed,
                  label: marker.label,
                  vertices: marker.vertices.map((v) => ({
                    x_m: v.x_mm / 1000,
                    y_m: v.y_mm / 1000,
                  })),
                  selected: 0,
                  missed: false,
                });
                return;
              }
              setPlacing({
                kind: 'move',
                id: marker.id,
                label: marker.label,
                point: null,
                missed: false,
              });
            }}
            onDelete={() => {
              void run(() => session.deleteAnnotation(marker.id, marker.revision));
            }}
          />
        );
      }
    }
  }

  return (
    <div className="app" inert={session.transferring} aria-busy={session.transferring}>
      <main className="map-area">
        <MapView
          key={mapKey}
          points={points}
          truth={layers.truth && !scene?.timeline.capture}
          reference={layers.reference}
          surface={layers.surface}
          site={site}
          scene={visible}
          selection={selection}
          tool={placing ? 'place' : 'navigate'}
          preview={placing?.kind === 'path' ? placing : (placing?.point ?? null)}
          onMap={setMap}
          onModeChange={onModeChange}
          onRendererProblem={onRendererProblem}
          onPick={setSelection}
          onPlace={onPlace}
        />
        <div className="overlay-top">
          <Toolbar
            mode={mode}
            switching={switching}
            disabled={controlsDisabled}
            editable={editable}
            placing={placing !== null}
            undoLabel={
              !busy && session.undoTarget
                ? session.undoTarget.deleted
                  ? 'Undo delete as copy'
                  : 'Undo'
                : null
            }
            onUndo={() => {
              void run(async () => {
                const result = await session.undo();
                if (result?.id != null) setSelection({ kind: 'annotation', id: result.id });
              });
            }}
            onMode={requestMode}
            onHome={() => map?.fitSite()}
            onNorthUp={() => map?.northUp()}
            onDraw={(closed) => {
              setPlacing({
                kind: 'path',
                target: null,
                label: closed ? 'Polygon' : 'Line',
                closed,
                vertices: [],
                selected: null,
                missed: false,
              });
            }}
            onCorrect={() => {
              setPlacing({
                kind: 'correction',
                target: null,
                height: '0',
                point: null,
                missed: false,
              });
            }}
            onAddMarker={startAdd}
          />
          {shell.update && (
            <div className="notice" role="status" data-testid="update-ready">
              <p>
                {shell.update.blocked ??
                  (shell.update.protocolChange
                    ? 'Update ready. It changes the saved-session protocol, so this saved session may not open after reloading.'
                    : 'Update ready. Reload to use it; the saved session reopens from this browser.')}
              </p>
              <button
                type="button"
                disabled={shell.update.applying || busy || session.transferring}
                onClick={offline.applyUpdate}
              >
                {shell.update.applying ? 'Reloading…' : 'Reload'}
              </button>
            </div>
          )}
          {session.notice && (
            <div className="notice" role="status">
              <p>{session.notice}</p>
              <button type="button" onClick={session.dismissNotice}>
                Dismiss
              </button>
            </div>
          )}
        </div>
        <div className="overlay-bottom" data-placing={placing !== null}>
          {placing && (
            <PlacementBar
              placing={placing}
              onPoint={onPlace}
              onPath={setPlacing}
              busy={busy}
              onHeight={(height) => {
                setPlacing((p) => (p?.kind === 'correction' ? { ...p, height } : p));
              }}
              onLabel={(label) => {
                setPlacing((p) => (p?.kind === 'add' ? { ...p, label } : p));
              }}
              onConfirm={() => {
                void confirmPlacement();
              }}
              onCancel={() => {
                setPlacing(null);
              }}
            />
          )}
          <Timeline
            timeline={scene?.timeline ?? null}
            tickMs={core.state === 'ready' ? core.session.tick_ms : 100}
            playing={playing}
            speed={session.speed}
            onPlay={play}
            onPause={pause}
            onStep={step}
            frozen={core.state !== 'ready'}
            gateway={gatewayStatus}
            onSpeed={session.setSpeed}
            onScrub={session.scrub}
            onLive={goLive}
            onCloseCapture={() => {
              setPlacing(null);
              setSelection(null);
              void session.closeCapture();
            }}
          />
        </div>
      </main>
      <DetailsPanel
        pointBudget={pointBudget}
        pointCount={points.length}
        onPointBudget={setPointBudget}
        layers={layers}
        onLayers={setLayers}
        visible={visible}
        session={session}
        selection={selection}
        selectionDetails={selectionDetails}
        mode={mode}
        switching={switching}
        problems={problems}
        onSelect={setSelection}
        onClearSelection={() => {
          setPlacing(null);
          setSelection(null);
        }}
        onRestartMap={restartMap}
        offline={shell.detail}
      />
    </div>
  );
}
