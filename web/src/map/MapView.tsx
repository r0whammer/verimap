import { useEffect, useRef } from 'react';
import type { SiteDto } from '../generated/protocol.ts';
import type { SceneSnapshot } from '../scene/model.ts';
import {
  CesiumMap,
  type DebugFrame,
  type MapEvents,
  type Pick,
  type Preview,
  type Tool,
} from './CesiumMap.ts';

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
    let adapter: CesiumMap;
    try {
      adapter = new CesiumMap(element, {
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
    map.current = adapter;
    shownSite.current = null;
    onMap(adapter);
    return () => {
      onMap(null);
      map.current = null;
      adapter.destroy();
    };
  }, [onMap]);

  useEffect(() => {
    const m = map.current;
    if (!m || !site) return;
    if (shownSite.current !== site) {
      m.setSite(site);
      m.fitSite();
      shownSite.current = site;
    }
    m.setCaptureCamera(scene?.timeline.capture?.camera);
    if (scene) {
      if (import.meta.env.MODE === 'bench') {
        const detail = { ...scene };
        window.dispatchEvent(new CustomEvent('bench-sync', { detail }));
        m.sync(detail.entities, detail.annotations, detail.chunks);
      } else m.sync(scene.entities, scene.annotations, scene.chunks);
    }
  }, [site, scene]);

  useEffect(() => {
    if (site) map.current?.setDepthPreview(points);
  }, [site, points]);

  useEffect(() => {
    const adapter = map.current;
    if (!adapter || !site) return;
    adapter.setReferenceVisible(reference);
    adapter.setSurfaceVisible(surface);
  }, [site, reference, surface]);

  useEffect(() => {
    map.current?.setSelection(selection);
  }, [selection]);

  useEffect(() => {
    map.current?.setTool(tool);
  }, [tool]);

  useEffect(() => {
    map.current?.setPreview(preview);
  }, [preview, site]);

  const debug = useRef<Worker | null>(null);
  const tick = scene?.timeline.tick;
  useEffect(() => {
    const adapter = map.current;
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
  }, [truth, site]);
  useEffect(() => {
    if (tick !== undefined) debug.current?.postMessage(BigInt(tick));
  }, [tick, truth, site]);
  return <div ref={container} className="map" aria-label="Map" role="application" />;
}
