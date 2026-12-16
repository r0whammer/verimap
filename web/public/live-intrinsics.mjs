// Rectilinear pinhole estimate for the actual, already cropped WebRTC image.
// Measure the long edge so rotating a phone 90 degrees swaps the axes.
const angle = (extent, focal) => (2 * Math.atan(extent / (2 * focal)) * 180) / Math.PI;

export function intrinsics(width, height, longFov) {
  if (![width, height].every((n) => Number.isInteger(n) && n > 0)) return undefined;
  if (!Number.isFinite(longFov) || longFov < 10 || longFov > 150) return undefined;
  const focal = Math.max(width, height) / (2 * Math.tan((longFov * Math.PI) / 360));
  return {
    fx: focal,
    fy: focal,
    cx: width / 2,
    cy: height / 2,
    horizontal: angle(width, focal),
    vertical: angle(height, focal),
  };
}

export function measuredFov(span, distance) {
  if (![span, distance].every((n) => Number.isFinite(n) && n > 0)) return undefined;
  return angle(span, distance);
}

export function mountCalibration(container, video) {
  const details = container.ownerDocument.createElement('details');
  details.innerHTML = `
    <summary>Camera field of view</summary>
    <label>Long edge (degrees)
      <input type="number" min="10" max="150" step="any" placeholder="Unknown" style="width:6em">
    </label>
    <p>Or face a flat wall squarely. Measure the visible span along the longer
    edge of the video and the distance from the lens to the wall.</p>
    <label>Span (m) <input type="number" min="0" step="any" style="width:6em"></label>
    <label>Distance (m) <input type="number" min="0" step="any" style="width:6em"></label>
    <button type="button">Estimate angle</button>
    <p>Recheck after changing zoom, lens or crop.</p>
    <output></output>`;
  const [fov, span, distance] = details.querySelectorAll('input');
  const report = details.querySelector('output');
  function update() {
    const camera = intrinsics(video.videoWidth, video.videoHeight, fov.valueAsNumber);
    report.textContent = !fov.validity.valid
      ? 'Enter an angle from 10 to 150 degrees.'
      : !camera
        ? 'Waiting for video and an angle.'
        : `Estimated ${camera.horizontal.toFixed(1)}° × ${camera.vertical.toFixed(1)}° · focal ${camera.fx.toFixed(1)} px at ${video.videoWidth} × ${video.videoHeight}`;
  }
  details.querySelector('button').onclick = () => {
    const estimate = measuredFov(span.valueAsNumber, distance.valueAsNumber);
    if (!estimate) {
      report.textContent = 'Enter two positive measurements.';
      return;
    }
    fov.value = estimate.toFixed(2);
    update();
  };
  fov.oninput = update;
  video.addEventListener('resize', update);
  video.addEventListener('emptied', () => {
    fov.value = span.value = distance.value = '';
    update();
  });
  update();
  container.append(details);
  return () => fov.valueAsNumber;
}
