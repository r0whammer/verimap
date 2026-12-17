import './map/cesium-base-url.ts';
import './styles.css';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App.tsx';
import { UI_BUILD } from './build-info.ts';
import { PROTOCOL_VERSION } from './generated/protocol.ts';
import { DEFAULT_TIMEOUT_MS, startOfflineShell } from './offline/shell.ts';

const offline = startOfflineShell({
  enabled: __VERIMAP_SW__,
  secure: window.isSecureContext,
  container: 'serviceWorker' in navigator ? navigator.serviceWorker : undefined,
  base: import.meta.env.BASE_URL,
  uiBuild: UI_BUILD,
  protocol: PROTOCOL_VERSION,
  reload: () => {
    window.location.reload();
  },
  timeoutMs: DEFAULT_TIMEOUT_MS,
});

const root = document.getElementById('root');
if (!root) throw new Error('index.html is missing #root');
createRoot(root).render(
  <StrictMode>
    <App offline={offline} />
  </StrictMode>,
);
