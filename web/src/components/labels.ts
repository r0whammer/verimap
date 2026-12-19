import type {
  EntityClassDto,
  FreshnessDto,
  GatewayStateDto,
  GatewayStatusDto,
  LiveAnchorOriginDto,
  PendingStateDto,
} from '../generated/protocol.ts';
import { elapsed } from '../format.ts';

// Kept apart from map/CesiumMap.ts so the panels that name classes do not
// pull the lazily loaded Cesium chunk into the app shell.
export const CLASS_LABEL: Record<EntityClassDto, string> = {
  vehicle: 'Vehicle',
  person: 'Person',
  animal: 'Animal',
  building: 'Building',
  obstacle: 'Obstacle',
  sensor: 'Sensor',
  unknown: 'Unknown',
};

export const FRESHNESS_LABEL: Record<FreshnessDto, string> = {
  active: 'Active',
  stale: 'Stale',
  expired: 'Expired',
};

/** How an opened live walk's own scene frame was anchored. */
export const WALK_ORIGIN: Record<LiveAnchorOriginDto, string> = {
  local_nominal: 'Indoor: metres from where the phone started',
  first_fix: 'GPS: anchored at the first accurate fix',
  configured: 'Configured anchor',
};

/** The replica summary in words. Only `current` means up to date. */
export const GATEWAY_STATE_LABEL: Record<GatewayStateDto, string> = {
  current: 'Current',
  catching_up: 'Catching up',
  resyncing: 'Resyncing',
  connecting: 'Connecting',
  reconnecting: 'Disconnected',
  wrong_site: 'Different site',
};

/** One line on how the replica relates to the gateway, beyond the badge. */
export function gatewayDetail(status: GatewayStatusDto): string {
  const at =
    status.sequence == null
      ? 'No scene yet'
      : `Event ${status.sequence} of ${status.head}${status.behind === '0' ? '' : `, ${status.behind} behind`}`;
  const gap = status.gap ? ', events missing' : '';
  const retry = status.retry_in_ms == null ? '' : `. Retrying in ${elapsed(status.retry_in_ms)}`;
  const heard = status.age_ms == null ? '' : `. Last heard ${elapsed(status.age_ms)} ago`;
  return `${at}${gap}${retry}${heard}.`;
}

/** Where a pending edit stands, in words. Gateway messages are untrusted
 * and returned for display as text only. */
export function pendingLabel(state: PendingStateDto): string {
  switch (state.state) {
    case 'sending':
      return 'Sending to the gateway';
    case 'accepted':
      return `Accepted as event ${state.sequence}; waiting for it to arrive`;
    case 'refused':
      return `Refused: ${state.message} (${state.code.replaceAll('_', ' ')})`;
    case 'unknown':
      return `Unconfirmed: ${state.message}`;
  }
}
