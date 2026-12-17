import type { EntityClassDto, FreshnessDto } from '../generated/protocol.ts';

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
