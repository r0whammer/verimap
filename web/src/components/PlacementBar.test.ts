import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { PlacementBar, type PathDraft, type Placing } from './PlacementBar.tsx';

const point = (x_m: number, y_m: number) => ({ x_m, y_m });

function html(placing: Placing, busy = false): string {
  return renderToStaticMarkup(
    createElement(PlacementBar, {
      placing,
      busy,
      onPoint: () => undefined,
      onPath: () => undefined,
      onHeight: () => undefined,
      onLabel: () => undefined,
      onConfirm: () => undefined,
      onCancel: () => undefined,
    }),
  );
}

function button(markup: string, name: string): string {
  const match = new RegExp(`<button\\b[^>]*>${name}</button>`).exec(markup);
  if (match === null) throw new Error(`missing ${name} button in ${markup}`);
  return match[0];
}

function path(overrides: Partial<PathDraft> = {}): PathDraft {
  return {
    kind: 'path',
    target: null,
    label: 'Fence',
    closed: false,
    vertices: [point(0, 0), point(1, 0)],
    selected: null,
    missed: false,
    ...overrides,
  };
}

describe('placement confirm', () => {
  it('stays enabled after a missed pick when the draft is already valid', () => {
    const line = html(path({ missed: true }));
    expect(line).toContain('Pick missed.');
    expect(button(line, 'Confirm')).not.toContain('disabled');
    expect(button(line, 'Cancel')).not.toContain('disabled');

    const polygon = html(
      path({
        closed: true,
        missed: true,
        vertices: [point(0, 0), point(1, 0), point(0, 1)],
      }),
    );
    expect(button(polygon, 'Confirm')).not.toContain('disabled');

    const marker = html({ kind: 'add', point: point(2, 3), label: 'Gate', missed: true });
    expect(marker).toContain('not on the ground plane');
    expect(button(marker, 'Confirm')).not.toContain('disabled');
  });

  it('stays disabled until the draft has a label and enough vertices', () => {
    expect(button(html(path({ vertices: [point(0, 0)], missed: true })), 'Confirm')).toContain(
      'disabled',
    );
    expect(
      button(
        html(path({ closed: true, missed: true, vertices: [point(0, 0), point(1, 0)] })),
        'Confirm',
      ),
    ).toContain('disabled');
    expect(button(html(path({ label: '  ', missed: true })), 'Confirm')).toContain('disabled');
    expect(button(html(path(), true), 'Confirm')).toContain('disabled');
    const move = html({ kind: 'move', id: 'op:1', label: 'Gate', point: null, missed: true });
    expect(button(move, 'Confirm')).toContain('disabled');
  });
});
