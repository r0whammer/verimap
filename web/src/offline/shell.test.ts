import { expect, test, vi } from 'vitest';
import {
  ask,
  isShellReply,
  startOfflineShell,
  type ShellEnv,
  type WorkerLike,
  type RegistrationLike,
} from './shell.ts';
import type { ShellReply } from './bundle.ts';

const info = {
  bundle: 'a',
  uiBuild: 'dev',
  protocol: { major: 0, minor: 8 },
  files: 2,
  bytes: 123,
};
const bundle = { type: 'verimap-bundle', info } as const;
function worker() {
  const listeners = new Set<() => void>();
  const w = {
    state: 'installing',
    reply: bundle as ShellReply | null,
    addEventListener(_type: 'statechange', listener: () => void) {
      listeners.add(listener);
    },
    change(state: string) {
      w.state = state;
      for (const callback of listeners) callback();
    },
    postMessage(_request: unknown, transfer: Transferable[]) {
      const port = transfer[0] as MessagePort;
      if (w.reply) port.postMessage(w.reply);
      port.close();
    },
  };
  return w;
}
function setup() {
  const active = worker();
  const reg = {
    active: active as WorkerLike | null,
    waiting: null as WorkerLike | null,
    installing: null as WorkerLike | null,
    found: vi.fn<() => void>(),
    addEventListener(_type: 'updatefound', listener: () => void) {
      reg.found.mockImplementation(listener);
    },
  };
  const container = {
    controller: active as WorkerLike | null,
    changed: vi.fn<() => void>(),
    register: vi.fn<() => Promise<RegistrationLike | undefined>>().mockResolvedValue(reg),
    addEventListener(_type: 'controllerchange', listener: () => void) {
      container.changed.mockImplementation(listener);
    },
  };
  const env: ShellEnv = {
    enabled: true,
    secure: true,
    container,
    base: '/',
    uiBuild: 'dev',
    protocol: info.protocol,
    reload: vi.fn(),
    timeoutMs: 500,
  };
  return { env, container, reg, active };
}
test('disabled contexts, failed registrations and message timeouts', async () => {
  const { env, container, active } = setup();
  for (const override of [{ enabled: false }, { secure: false }, { container: undefined }]) {
    expect(startOfflineShell({ ...env, ...override }).getSnapshot().status).toBe('off');
  }
  expect(container.register).not.toHaveBeenCalled();
  container.register.mockResolvedValueOnce(undefined);
  const disabled = startOfflineShell(env);
  await Promise.resolve();
  expect(disabled.getSnapshot().detail).toContain('registration is disabled');
  for (const error of [new Error('bad'), 'bad']) {
    container.register.mockRejectedValueOnce(error);
    const shell = startOfflineShell(env);
    await Promise.resolve();
    expect(shell.getSnapshot().detail).toContain('bad');
  }
  for (const value of [
    null,
    1,
    {},
    { type: 'other' },
    { type: 'verimap-bundle' },
    { type: 'verimap-bundle', info: null },
    { type: 'verimap-activate' },
  ])
    expect(isShellReply(value)).toBe(false);
  for (const reply of [null, {}]) {
    active.reply = reply as ShellReply | null;
    expect(await ask(active, { type: 'verimap-bundle' }, 20)).toBeNull();
  }
});
test('initial install, subscription, failed install and retry', async () => {
  const { env, reg, container, active } = setup();
  container.controller = null;
  reg.active = null;
  const shell = startOfflineShell(env);
  const listener = vi.fn();
  const unsubscribe = shell.subscribe(listener);
  await Promise.resolve();
  reg.found();
  reg.installing = active;
  reg.found();
  reg.found();
  expect(shell.getSnapshot().status).toBe('installing');
  active.change('redundant');
  expect(shell.getSnapshot().status).toBe('failed');
  unsubscribe();
  const retry = worker();
  reg.installing = retry;
  reg.found();
  retry.change('installed');
  retry.change('activated');
  expect(shell.getSnapshot().detail).toContain('next load');
  expect(listener).toHaveBeenCalledTimes(2);
});
test('compares UI and negotiated protocol with the active build', async () => {
  for (const change of [
    { uiBuild: 'new' },
    { protocol: { major: 1, minor: 8 } },
    { protocol: { major: 0, minor: 9 } },
    {},
  ]) {
    const { env } = setup();
    const shell = startOfflineShell({ ...env, ...change });
    await expect
      .poll(() => shell.getSnapshot().detail)
      .toContain(Object.keys(change).length ? 'differs' : 'Available offline');
  }
});
test('waiting install, activation errors and operator-initiated reload', async () => {
  const { env, container, reg } = setup();
  const waiting = worker();
  reg.installing = waiting;
  const shell = startOfflineShell(env);
  shell.applyUpdate();
  await Promise.resolve();
  container.changed();
  waiting.change('redundant');
  expect(shell.getSnapshot().detail).toContain('failed');
  const next = worker();
  reg.installing = next;
  reg.found();
  next.change('installed');
  await expect.poll(() => shell.getSnapshot().update?.next).toEqual(info);
  shell.applyUpdate();
  reg.waiting = next;
  next.reply = { type: 'verimap-activate', ok: false, reason: 'blocked' };
  shell.applyUpdate();
  shell.applyUpdate();
  await expect.poll(() => shell.getSnapshot().update?.blocked).toBe('blocked');
  next.reply = bundle;
  shell.applyUpdate();
  await expect.poll(() => shell.getSnapshot().update?.blocked).toContain('try again');
  expect(env.reload).not.toHaveBeenCalled();
  next.reply = { type: 'verimap-activate', ok: true };
  shell.applyUpdate();
  await new Promise((resolve) => setTimeout(resolve, 20));
  container.changed();
  expect(env.reload).toHaveBeenCalledOnce();
});
test('already waiting on page load, including unavailable bundle details', async () => {
  for (const installing of [true, false]) {
    const { env, reg } = setup();
    const next = worker();
    reg.waiting = next;
    if (installing) reg.installing = worker();
    next.reply = installing
      ? { type: 'verimap-activate', ok: true }
      : { ...bundle, info: { ...info, protocol: { major: 1, minor: 0 } } };
    const shell = startOfflineShell(env);
    await expect.poll(() => shell.getSnapshot().update?.protocolChange).toBe(!installing);
  }
});
