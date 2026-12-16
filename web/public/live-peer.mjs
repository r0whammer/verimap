/* global RTCPeerConnection */
export async function connectLive({
  role,
  code,
  stream,
  onCode,
  onStream,
  onStatus,
  onEnd,
  onChannel,
  signal,
}) {
  const phone = role === 'phone';
  const pc = new RTCPeerConnection({ iceServers: [] });
  let key,
    closed = false,
    timer,
    timeout;
  async function request(action, fields = {}) {
    const response = await fetch('/signal', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ action, key, ...fields }),
      keepalive: action === 'leave',
      signal: AbortSignal.timeout(8000),
    });
    const data = await response.json();
    if (!response.ok) throw Error(data.error || 'Pairing ended or expired. Pair again.');
    return data;
  }
  function leave() {
    if (key) void request('leave').catch(() => {});
  }
  function close(reason) {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    clearTimeout(timeout);
    globalThis.removeEventListener('pagehide', cancel);
    signal?.removeEventListener('abort', cancel);
    pc.close();
    leave();
    if (reason) onEnd?.(reason);
  }
  const cancel = () => close();
  globalThis.addEventListener('pagehide', cancel);
  signal?.addEventListener('abort', cancel);
  const fail = (error) => close(error.message || 'Connection lost. Pair again.');
  const send = (message) => request('send', { message });
  async function describe(description) {
    await pc.setLocalDescription(description);
    if (pc.iceGatheringState !== 'complete') {
      await new Promise((resolve) => {
        const done = () => {
          clearTimeout(wait);
          pc.onicegatheringstatechange = null;
          resolve();
        };
        const wait = setTimeout(done, 3500);
        pc.onicegatheringstatechange = () => {
          if (pc.iceGatheringState === 'complete') done();
        };
      });
    }
    if (closed) return;
    if (!/^a=candidate:/m.test(pc.localDescription.sdp)) {
      close(
        'This browser blocked direct Wi-Fi connections (WebRTC IP handling policy). ' +
          'Allow local connections in its privacy settings or use Chrome, then pair again. ' +
          'See Troubleshooting below.',
      );
      return;
    }
    await send(pc.localDescription);
  }
  pc.ontrack = ({ streams }) => onStream?.(streams[0]);
  // Sensor data (docs/live-sensors.md). The phone opens the only channel.
  pc.ondatachannel = ({ channel }) => {
    if (!phone && channel.label === 'verimap-sensors' && onChannel) onChannel(channel);
    else channel.close();
  };
  pc.onconnectionstatechange = () => {
    if (closed) return;
    const state = pc.connectionState;
    if (state === 'connected') {
      clearTimeout(timeout);
      onStatus?.('Live');
    }
    if (state === 'failed' || state === 'closed') close('Connection lost. Pair again.');
    if (state === 'disconnected') onStatus?.('Reconnecting…');
  };
  function watch() {
    timeout = setTimeout(
      () => close('No video connection. Check both devices are on the same Wi-Fi and pair again.'),
      20000,
    );
  }
  async function poll() {
    try {
      const { messages } = await request('poll');
      for (const message of messages) {
        if (closed) return;
        if (!phone) {
          watch();
          onStatus?.('Connecting…');
        }
        await pc.setRemoteDescription(message);
        if (!phone) await describe(await pc.createAnswer());
      }
      if (!closed) timer = setTimeout(poll, pc.connectionState === 'connected' ? 1500 : 400);
    } catch (error) {
      fail(error);
    }
  }
  try {
    signal?.throwIfAborted();
    const result = await request(phone ? 'join' : 'create', phone ? { code: String(code) } : {});
    key = result.key;
    if (closed) {
      leave();
      return cancel;
    }
    if (phone) {
      watch();
      pc.addTrack(stream.getVideoTracks()[0], stream);
      // Create the channel before the offer so the single non-trickle offer includes it.
      if (onChannel) onChannel(pc.createDataChannel('verimap-sensors'));
      onStatus?.('Connecting…');
      await describe(await pc.createOffer());
    } else {
      onCode?.(result.code);
      onStatus?.('Waiting for phone');
    }
    if (!closed) void poll();
    return cancel;
  } catch (error) {
    cancel();
    throw error;
  }
}
