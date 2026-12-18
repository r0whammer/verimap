import { useEffect, useRef, useState } from 'react';
import type { SiteDto } from '../generated/protocol.ts';
import type { SceneSnapshot } from '../scene/model.ts';
import type { CesiumMap, DebugFrame, MapEvents, Pick, Preview, Tool } from './CesiumMap.ts';

// The adapter and Cesium, most of the code, load as a separate chunk so the
// controls render before Cesium has been evaluated. index.html preloads the
// chunk (vite.config.ts), so its download starts with the app shell, and the
// offline bundle caches it like every other asset.
const loadMap = () => import('./CesiumMap.ts');

export interface MapViewProps extends MapEvents {
  reference: boolean;
  surface: boolean;
  truth: boolean;
  site: SiteDto | null;
  points: SceneSnapshot['depthPreview'];
  scene: SceneSnapshot | null;
  selection: Pick | null;
  tool: Tool;
  /** An uncommitted placement to preview, scene metres. */
  preview: Preview;
  /** Receives the adapter once created, and `null` when it is destroyed. */
  onMap: (map: CesiumMap | null) => void;
}

/** Hosts the Cesium adapter for the component's lifetime and pushes the
 * current props into it. A new adapter (after a remount) is rebuilt from
 * the props alone, so it always matches the authoritative scene. */
export function MapView({
  points,
  reference,
  surface,
  truth,
  site,
  scene,
  selection,
  tool,
  preview,
  onMap,
  ...callbacks
}: MapViewProps) {
  const container = useRef<HTMLDivElement>(null);
  const map = useRef<CesiumMap | null>(null);
  // Effects that configure the adapter rerun when it arrives.
  const [adapter, setAdapter] = useState<CesiumMap | null>(null);
  const shownSite = useRef<SiteDto | null>(null);
  // The adapter lives longer than any one render; it calls the latest
  // callbacks through this ref.
  const events = useRef<MapEvents>(callbacks);
  useEffect(() => {
    events.current = callbacks;
  });

  useEffect(() => {
    const element = container.current;
    if (!element) return;
    let created: CesiumMap | null = null;
    let cancelled = false;
    loadMap().then(
      ({ CesiumMap }) => {
        if (cancelled) return;
        try {
          created = new CesiumMap(element, {
            onModeChange: (mode) => {
              events.current.onModeChange(mode);
            },
            onRendererProblem: (message) => {
              events.current.onRendererProblem(message);
            },
            onPick: (pick) => {
              events.current.onPick(pick);
            },
            onPlace: (point) => {
              events.current.onPlace(point);
            },
          });
        } catch (e) {
          events.current.onRendererProblem(`the map could not start: ${String(e)}`);
          return;
        }
        map.current = created;
        shownSite.current = null;
        setAdapter(created);
        onMap(created);
      },
      (e: unknown) => {
        if (!cancelled) events.current.onRendererProblem(`the map could not load: ${String(e)}`);
      },
    );
    return () => {
      cancelled = true;
      if (!created) return;
      onMap(null);
      map.current = null;
      setAdapter(null);
      created.destroy();
    };
  }, [onMap]);

  useEffect(() => {
    const m = adapter;
    if (!m || !site) return;
    if (shownSite.current !== site) {
      m.setSite(site);
      m.fitSite();
      shownSite.current = site;
    }
    m.setCaptureCamera(scene?.timeline.capture?.camera, scene?.timeline.capture?.trail);
    if (scene) {
      if (import.meta.env.MODE === 'bench') {
        const detail = { ...scene };
        window.dispatchEvent(new CustomEvent('bench-sync', { detail }));
        m.sync(detail.entities, detail.annotations, detail.chunks);
      } else m.sync(scene.entities, scene.annotations, scene.chunks);
    }
  }, [adapter, site, scene]);

  useEffect(() => {
    if (site) adapter?.setDepthPreview(points);
  }, [adapter, site, points]);

  useEffect(() => {
    if (!adapter || !site) return;
    adapter.setReferenceVisible(reference);
    adapter.setSurfaceVisible(surface);
  }, [adapter, site, reference, surface]);

  useEffect(() => {
    adapter?.setSelection(selection);
  }, [adapter, selection]);

  useEffect(() => {
    adapter?.setTool(tool);
  }, [adapter, tool]);

  useEffect(() => {
    adapter?.setPreview(preview);
  }, [adapter, preview, site]);

  const debug = useRef<Worker | null>(null);
  const tick = scene?.timeline.tick;
  useEffect(() => {
    if (!truth || !site || !adapter) return;
    const worker = new Worker(new URL('../worker/core.worker.ts', import.meta.url), {
      type: 'module',
      name: 'verimap-debug',
    });
    debug.current = worker;
    const fail = () => {
      events.current.onRendererProblem('Debug truth unavailable');
      worker.terminate();
      debug.current = null;
    };
    worker.onerror = fail;
    worker.onmessage = (event: MessageEvent<string | null>) => {
      if (event.data === null) {
        fail();
        return;
      }
      adapter.setTruth(JSON.parse(event.data) as DebugFrame);
      container.current?.setAttribute('data-debug', 'active');
    };
    const element = container.current;
    return () => {
      element?.removeAttribute('data-debug');
      worker.terminate();
      debug.current = null;
      if (map.current === adapter) adapter.setTruth(null);
    };
  }, [adapter, truth, site]);
  useEffect(() => {
    if (tick !== undefined) debug.current?.postMessage(BigInt(tick));
  }, [adapter, tick, truth, site]);
  return <div ref={container} className="map" aria-label="Map" role="application" />;
}
