/* global document */
// The saved-walk panel (docs/live-ingest.md#saved-walk). A walk saved by an
// earlier page is offered read-only. Until the person keeps or discards it,
// a new live map is held in memory, unsaved, so nothing replaces the saved
// walk without an explicit choice.
import { clearWalk, openWalk, readBatches, readHead, storageReason } from './live-walk-store.mjs';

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
export function attachWalkPanel({ onView }) {
  const get = (selector) => document.querySelector(selector);
  const toggle = get('#walk-save');
  const view = get('#walk-view');
  const keep = get('#walk-keep');
  const discard = get('#walk-discard');
  const download = get('#walk-download');
  const status = get('#walk-status');
  let db;
  let unavailable;
  let stored = null; // The head this page believes is in the slot.
  let pending = false; // An earlier walk awaits keep or discard.
  let kept = false;
  let held; // A live map held in memory until the decision.
  let confirmTimer;
  toggle.checked = wanted();

  function render(message) {
    const offer = pending && stored;
    keep.hidden = !offer;
    view.hidden = !stored || !!stored.damaged;
    discard.hidden = download.hidden = !stored;
    if (message !== undefined) status.textContent = message;
    else if (unavailable) status.textContent = 'Not saving: ' + unavailable;
    else if (offer)
      status.textContent =
        'A walk from earlier is saved: ' +
        describeWalk(stored) +
        '. View it, keep it, or discard it to save new maps.';
    else if (stored) status.textContent = 'Saved: ' + describeWalk(stored) + '.';
    else status.textContent = toggle.checked ? 'Nothing saved yet.' : 'Saving is off.';
  }

  let loaded = false;
  const ready = (async () => {
    await load();
    loaded = true;
    // A map that started before the slot was read was held; save it now
    // unless an earlier walk needs a decision.
    if (held && !pending && !unavailable && !stored?.damaged && toggle.checked) {
      held.save('save', stored);
      held = undefined;
    } else if (held && !pending) {
      held.save('off', null, unavailable ?? 'Saving is unavailable.');
      held = undefined;
    }
  })();
  async function load() {
    try {
      db = await openWalk();
      stored = await readHead(db);
      pending = !!stored;
    } catch (error) {
      unavailable = storageReason(error);
      if (db) {
        // A damaged slot can still be discarded.
        stored = { damaged: true, walk: null, batches: 0, bytes: 0 };
        unavailable = undefined;
        render('The saved walk is damaged or from an unsupported version: ' + error.message);
        view.hidden = keep.hidden = download.hidden = true;
        discard.hidden = false;
        return;
      }
    }
    render();
  }

  view.onclick = async () => {
    await ready;
    if (stored && !stored.damaged) onView(stored);
  };
  keep.onclick = () => {
    pending = false;
    kept = true;
    held?.save('off', null, 'You kept the earlier saved walk.');
    held = undefined;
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
    try {
      await clearWalk(db, stored?.damaged ? undefined : stored);
    } catch (error) {
      render('Not discarded: ' + storageReason(error));
      return;
    }
    stored = null;
    pending = kept = false;
    // A map held for this decision is saved from its start now.
    held?.save('save', null);
    held = undefined;
    render('Discarded.');
  };
  download.onclick = async () => {
    await ready;
    try {
      const head = stored;
      const lines = [];
      for (let key = 1; key <= head.batches; key += 32) {
        for (const batch of await readBatches(db, key, 32))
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

  let active; // The current live map's save controls.
  return {
    ready,
    /** Save options for a new live map; held until the slot has been read. */
    options() {
      if (!toggle.checked) return { state: 'off', reason: 'Saving is off.' };
      if (!loaded) return { state: 'hold' };
      if (unavailable) return { state: 'off', reason: unavailable };
      if (stored?.damaged) return { state: 'off', reason: 'Discard the damaged saved walk first.' };
      if (kept) return { state: 'off', reason: 'You kept the earlier saved walk.' };
      if (pending) return { state: 'hold' };
      return { state: 'save', before: stored };
    },
    /** A save report from the current live map. */
    update(report, map) {
      active = ['save', 'saving', 'saved', 'hold'].includes(report.state) ? map : undefined;
      held = report.state === 'hold' ? map : undefined;
      if (report.head) stored = report.head;
      if (!pending) render();
    },
  };
}
