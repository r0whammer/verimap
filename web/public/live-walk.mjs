/* global document */
// The saved-walk panel (docs/live-ingest.md#saved-walk). A walk saved by an
// earlier page is offered read-only. Until the person keeps or discards it,
// a new live map is held in memory, unsaved, so nothing replaces the saved
// walk without an explicit choice. The panel re-reads the slot whenever any
// page or worker of this origin announces a change, and when the page is
// shown again, so it describes what IndexedDB holds, not what it once held.
import {
  CHANNEL,
  clearWalk,
  equal,
  openWalk,
  readBatches,
  readRawHead,
  storageReason,
  validHead,
} from './live-walk-store.mjs';

/** The slot as the panel keeps it: null, a valid head, or `{ damaged, raw }`. */
export function slot(raw) {
  if (raw === undefined) return null;
  return validHead(raw) ? raw : { damaged: true, raw };
}

/**
 * Compares the slot as just read (`next`, see `slot`) with the head the
 * panel believes is saved (`stored`), on a page whose saving map is on walk
 * `mine` (undefined if none) and has reported `written` a batch. Returns the
 * head to believe, whether the slot holds a different walk than believed
 * (`changed`), and whether the page's map lost what it saved (`lost`).
 */
export function reconcile(stored, next, { mine, written } = {}) {
  const lost = !!(mine && written && next?.walk !== mine);
  const unchanged =
    (stored === null && next === null) ||
    (!!stored?.damaged && !!next?.damaged && equal(stored.raw, next.raw)) ||
    (stored?.walk !== undefined && stored.walk === next?.walk);
  if (!unchanged) return { stored: next, changed: true, lost };
  // The same walk: keep the later of the two, since a save report can be
  // ahead of a read that began before its write, and the reverse.
  const later = next?.walk && next.batches > stored.batches ? next : stored;
  return { stored: later, changed: false, lost };
}

const SAVE_KEY = 'verimap.live.saveWalk';

function wanted() {
  try {
    return globalThis.localStorage?.getItem(SAVE_KEY) !== 'off';
  } catch {
    return true;
  }
}

function remember(on) {
  try {
    globalThis.localStorage?.setItem(SAVE_KEY, on ? 'on' : 'off');
  } catch {
    // Storage unavailable: the choice lasts this page.
  }
}

/** One line describing a stored head. */
export function describeWalk(head, now = Date.now()) {
  const minutes = Math.max(0, Math.round((now - head.savedAt) / 60000));
  const age =
    minutes < 1
      ? 'just now'
      : minutes < 120
        ? minutes + ' min ago'
        : Math.round(minutes / 60) + ' h ago';
  return [
    head.mode === 'gps' ? 'Outdoor (GPS)' : 'Indoor (local)',
    head.events + (head.events === 1 ? ' event' : ' events'),
    head.depthFrames + (head.depthFrames === 1 ? ' depth frame' : ' depth frames'),
    (head.bytes / 1048576).toFixed(2) + ' MiB',
    'saved ' + age,
  ].join(' · ');
}

/**
 * Wires #walk-panel. `onView(head)` opens the saved walk read-only. Returns
 * `options()` for a new live map's worker, and `update(report, map)` for
 * each save report from that map.
 */
let attached;
export function attachWalkPanel({ onView }) {
  // One controller owns the panel. A second attach replaces the first so a
  // leftover listener cannot refresh the status after a same-tab discard.
  attached?.dispose();
  const get = (selector) => document.querySelector(selector);
  const toggle = get('#saved-walk-save');
  const view = get('#walk-view');
  const keep = get('#walk-keep');
  const discard = get('#walk-discard');
  const download = get('#walk-download');
  const status = get('#saved-walk-status');
  let db;
  let unavailable;
  let stored = null; // The head this page believes is in the slot.
  let pending = false; // An earlier walk awaits keep or discard.
  let kept = false;
  let held; // A live map held in memory until the decision.
  let confirmTimer;
  let active; // The current live map's save controls.
  let mine; // Walk ID of the current map while it may save (its reports).
  let written = false; // Whether that map reports a durable batch.
  const lostHere = new Set(); // Walks this page declared lost.
  let version = 0; // Bumped by every local change of `stored`.
  let noted = false; // The status shows a one-off message.
  let discarding = false; // A local discard is in progress.
  let disposed = false;
  toggle.checked = wanted();

  function describe() {
    if (unavailable) return 'Not saving: ' + unavailable;
    if (stored?.damaged) return 'The saved walk is damaged or from an unsupported version.';
    if (pending && stored)
      return (
        'A walk from earlier is saved: ' +
        describeWalk(stored) +
        '. View it, keep it, or discard it to save new maps.'
      );
    if (stored) return 'Saved: ' + describeWalk(stored) + '.';
    return toggle.checked ? 'Nothing saved yet.' : 'Saving is off.';
  }
  function render(message) {
    if (disposed) return;
    // A damaged slot can still be discarded, if it is still the same value.
    const usable = !!stored && !stored.damaged;
    keep.hidden = !(pending && usable);
    view.hidden = download.hidden = !usable;
    discard.hidden = !stored;
    noted = message !== undefined;
    status.textContent = message ?? describe();
  }

  let loaded = false;
  const ready = (async () => {
    await load();
    loaded = true;
    release();
  })();
  async function load() {
    let raw;
    try {
      db = await openWalk();
      raw = await readRawHead(db);
    } catch (error) {
      if (disposed) return;
      unavailable = storageReason(error);
      render();
      return;
    }
    if (disposed) {
      db.close();
      return;
    }
    stored = slot(raw);
    pending = !!stored && !stored.damaged;
    render();
  }

  // Declares the current map's walk lost: nothing it wrote is claimed.
  function loseMine(reason) {
    lostHere.add(mine);
    active?.save('lost', null, reason);
    mine = active = undefined;
    written = false;
  }
  // Re-reads the slot, one read at a time, and shows what it holds. `note`
  // prefixes the status; a change made elsewhere is always said.
  let queue = Promise.resolve();
  function refresh(note) {
    queue = queue.then(() => reread(note));
    return queue;
  }
  async function reread(note) {
    if (disposed || !loaded || !db || discarding) return;
    let next;
    for (;;) {
      const at = version;
      try {
        next = slot(await readRawHead(db));
      } catch (error) {
        render(
          'Could not re-read browser storage: ' +
            storageReason(error) +
            ' What is shown may be out of date.',
        );
        return;
      }
      // A save report or discard landed during the read: read again.
      if (at === version) break;
    }
    const result = reconcile(stored, next, { mine, written });
    if (result.lost) loseMine('The saved walk changed in another tab.');
    stored = result.stored;
    if (result.changed && !(mine && stored?.walk === mine)) {
      // Another page discarded, replaced or damaged the slot. A walk saved
      // elsewhere is offered like one found at load.
      pending = !!stored && !stored.damaged;
      kept = false;
      release();
      render((note ?? 'The saved walk changed in another tab.') + ' ' + describe());
    } else if (note) render(note + ' ' + describe());
    else if (!noted || result.changed) render();
  }
  let channel;
  try {
    channel = new BroadcastChannel(CHANNEL);
    // The current map's own writes need no read: its reports say them.
    channel.onmessage = ({ data }) => {
      if (!(mine && data?.walk === mine)) void refresh();
    };
  } catch {
    // No BroadcastChannel: re-read when the page is shown again.
  }
  const onVisible = () => {
    if (document.visibilityState === 'visible') void refresh();
  };
  const onFocus = () => void refresh();
  document.addEventListener('visibilitychange', onVisible);
  globalThis.addEventListener('focus', onFocus);
  function dispose() {
    disposed = true;
    clearTimeout(confirmTimer);
    channel?.close();
    document.removeEventListener('visibilitychange', onVisible);
    globalThis.removeEventListener('focus', onFocus);
    db?.close();
  }
  // A map held only because the slot had not been read, or for a decision
  // that has been made, gets that decision. Called whenever either changes,
  // so the order of the slot read and the map's first hold report does not
  // matter; the worker ignores a repeated decision.
  function release() {
    if (disposed || !held || !loaded || pending) return;
    const map = held;
    held = undefined;
    const choice = options();
    if (choice.state === 'save') map.save('save', choice.before);
    else map.save('off', null, choice.reason);
  }

  view.onclick = async () => {
    await ready;
    if (stored && !stored.damaged) onView(stored);
  };
  keep.onclick = () => {
    pending = false;
    kept = true;
    release();
    render('Kept. New maps on this page are not saved; discard the walk to save them.');
  };
  discard.onclick = async () => {
    if (discard.dataset.confirm !== 'yes') {
      discard.dataset.confirm = 'yes';
      discard.textContent = 'Confirm discard';
      clearTimeout(confirmTimer);
      confirmTimer = setTimeout(() => {
        delete discard.dataset.confirm;
        discard.textContent = 'Discard saved walk';
      }, 5000);
      return;
    }
    clearTimeout(confirmTimer);
    delete discard.dataset.confirm;
    discard.textContent = 'Discard saved walk';
    await ready;
    discarding = true;
    try {
      await queue;
      if (!db) throw Error(unavailable ?? 'Browser storage is unavailable.');
      await clearWalk(db, stored);
    } catch (error) {
      discarding = false;
      // Refused because the slot changed: show what it holds now.
      if (error?.conflict) await refresh('Not discarded: the saved walk changed meanwhile.');
      else render('Not discarded: ' + storageReason(error));
      return;
    }
    version += 1;
    stored = null;
    pending = kept = false;
    // The current map was saving into the discarded walk: what it saved is
    // gone, so it stops saving and claims nothing.
    if (mine && !held) loseMine('The saved walk was discarded on this page.');
    // A map held for this decision is saved from its start now.
    release();
    render('Discarded.');
    discarding = false;
  };
  download.onclick = async () => {
    await ready;
    try {
      const head = stored;
      const lines = [];
      for (let key = 1; key <= head.batches; key += 32) {
        for (const batch of await readBatches(db, key, Math.min(32, head.batches - key + 1)))
          for (const step of batch.steps) lines.push(JSON.stringify(step) + '\n');
      }
      // The map-input recording format (web/scripts/replay-map-inputs.mjs).
      const header = {
        format: 'verimap-map-inputs',
        version: 1,
        mode: head.mode,
        drains: lines.length,
      };
      const link = document.createElement('a');
      link.download = 'verimap-saved-walk-' + head.savedAt + '.jsonl';
      link.href = URL.createObjectURL(
        new Blob([JSON.stringify(header) + '\n', ...lines], { type: 'application/x-ndjson' }),
      );
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 30000);
    } catch (error) {
      render('Download failed: ' + storageReason(error));
    }
  };
  toggle.onchange = () => {
    remember(toggle.checked);
    if (!toggle.checked) {
      held = undefined;
      active?.save('off', null, 'Saving was turned off. What was saved stays until discarded.');
    }
    render();
  };

  /** Save options for a new live map; held until the slot has been read. */
  function options() {
    if (!toggle.checked) return { state: 'off', reason: 'Saving is off.' };
    if (!loaded) return { state: 'hold' };
    if (unavailable) return { state: 'off', reason: unavailable };
    if (stored?.damaged) return { state: 'off', reason: 'Discard the damaged saved walk first.' };
    if (kept) return { state: 'off', reason: 'You kept the earlier saved walk.' };
    if (pending) return { state: 'hold' };
    return { state: 'save', before: stored };
  }
  attached = {
    ready,
    dispose,
    options,
    /** A save report from the current live map. */
    update(report, map) {
      if (lostHere.has(report.walk)) {
        // Reports of a walk this page declared lost, some sent before the
        // worker heard it, claim nothing.
        active = held = mine = undefined;
        written = false;
        return;
      }
      const saving = ['save', 'saving', 'saved', 'hold'].includes(report.state);
      active = saving ? map : undefined;
      held = report.state === 'hold' ? map : undefined;
      mine = saving ? report.walk : undefined;
      written = saving && !!report.head;
      if (report.conflict) {
        // Another tab changed the slot: what this page saved may be gone.
        // Show what is there now.
        void refresh('Not saving: the saved walk changed in another tab.');
        return;
      }
      if (report.head) {
        stored = report.head;
        version += 1;
      }
      release();
      if (!pending) render();
    },
  };
  return attached;
}
