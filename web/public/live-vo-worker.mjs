// EXPERIMENTAL visual odometry worker (#106, docs/live-vo.md). Runs the
// estimator off the page thread. One frame at a time: the page sends the
// next frame only after this worker answers, and drops frames meanwhile.
//
// In:  { type: 'start', firstSeq } (a fresh estimator), { type: 'frame', frame,
//      nextSeq } (createEstimator().step input and the next free sequence),
//      { type: 'undelivered' },
//      { type: 'interrupt' }, { type: 'stop' }.
// Out: { type: 'step', result, stats, ms } for each frame,
//      { type: 'stopped', message } for stop.
import { createEstimator } from './live-vo.mjs';

let estimator;

globalThis.onmessage = ({ data }) => {
  if (data?.type === 'start') {
    estimator = createEstimator({ firstSeq: data.firstSeq });
    return;
  }
  if (!estimator) return;
  if (data.type === 'undelivered') estimator.notDelivered();
  else if (data.type === 'interrupt') estimator.interrupt();
  else if (data.type === 'stop') {
    globalThis.postMessage({ type: 'stopped', message: estimator.stop() });
    estimator = undefined;
  } else if (data.type === 'frame') {
    const start = performance.now();
    estimator.continueFrom(data.nextSeq);
    const result = estimator.step(data.frame);
    // Only plain values cross back: the pose message and the diagnostics.
    const { message, state, reason, tracks, inliers } = result;
    globalThis.postMessage({
      type: 'step',
      result: { message, state, reason, tracks, inliers },
      stats: estimator.stats(),
      ms: performance.now() - start,
    });
  }
};
