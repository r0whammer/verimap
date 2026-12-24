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
import { createEstimatorHandler } from './live-vo.mjs';

const handle = createEstimatorHandler((message) => globalThis.postMessage(message));
globalThis.onmessage = ({ data }) => handle(data);
