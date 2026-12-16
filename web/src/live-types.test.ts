import { describe, expect, it } from 'vitest';
import {
  LIVE_CONTRACT_VERSION,
  type LiveIngestEventDto,
  type LiveMessageDto,
} from './generated/live.ts';

// Runtime validation is in Rust
// (verimap-protocol::live). These checks keep the generated names and shapes
// usable from TypeScript and fail `tsc` if regeneration renames them.
describe('generated live sensor types', () => {
  it('matches the wire version used by the phone', () => {
    const messages = [
      {
        v: 1,
        kind: 'hello',
        source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
        clock: 'phone-perf',
        wall_unix_ms: '1765800000000',
        t_us: '0',
        ua: 'test',
      },
      { v: 1, kind: 'screen', seq: '0', t_us: '1', angle_deg: 90 },
      { v: 1, kind: 'orientation', seq: '1', t_us: '2', absolute: true, quat_xyzw: [0, 0, 0, 1] },
    ] satisfies LiveMessageDto[];
    for (const message of messages) expect(message.v).toBe(LIVE_CONTRACT_VERSION);
  });

  it('describes batch errors', () => {
    const error = {
      type: 'error',
      code: 'batch_too_large',
      message: '257 messages',
    } satisfies LiveIngestEventDto;
    expect(error.type).toBe('error');
  });
});
