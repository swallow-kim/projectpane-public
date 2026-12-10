import { describe, expect, it, vi, type Mock } from 'vitest';
import { bindShellMenuPhase } from './shell-menu-phase';

type Handler = (event: { payload: unknown }) => void;

function fakeListen() {
  const state: { handler?: Handler; event?: string; stop: Mock<() => void>; resolve?: () => void } = { stop: vi.fn<() => void>() };
  const listen = (event: string, handler: Handler) => new Promise<() => void>(resolve => {
    state.event = event; state.handler = handler;
    state.resolve = () => resolve(state.stop);
  });
  return { state, listen };
}

describe('bindShellMenuPhase', () => {
  it('reports known phases from the native event', () => {
    const { state, listen } = fakeListen();
    const changed = vi.fn();
    bindShellMenuPhase(listen, changed);
    expect(state.event).toBe('projectpane-shell-menu');
    for (const phase of ['preparing', 'tracking', 'invoked', 'cancelled', 'inactive', 'failed']) state.handler?.({ payload: phase });
    expect(changed.mock.calls.map(call => call[0])).toEqual(['preparing', 'tracking', 'invoked', 'cancelled', 'inactive', 'failed']);
  });

  it('accepts the invoking phase', () => {
    const { state, listen } = fakeListen();
    const changed = vi.fn();
    bindShellMenuPhase(listen, changed);
    state.handler?.({ payload: 'invoking' });
    expect(changed).toHaveBeenCalledWith('invoking');
  });

  it('ignores payloads that are not a known phase', () => {
    const { state, listen } = fakeListen();
    const changed = vi.fn();
    bindShellMenuPhase(listen, changed);
    state.handler?.({ payload: 42 });
    state.handler?.({ payload: 'other' });
    state.handler?.({ payload: null });
    expect(changed).not.toHaveBeenCalled();
  });

  it('releases the listener on dispose, even when the promise settles afterwards', async () => {
    const { state, listen } = fakeListen();
    const changed = vi.fn();
    const binding = bindShellMenuPhase(listen, changed);
    state.resolve?.();
    await Promise.resolve(); await Promise.resolve();
    binding.dispose();
    expect(state.stop).toHaveBeenCalledTimes(1);

    const late = fakeListen();
    const lateBinding = bindShellMenuPhase(late.listen, changed);
    lateBinding.dispose();
    expect(late.state.stop).not.toHaveBeenCalled();
    late.state.resolve?.();
    await Promise.resolve(); await Promise.resolve();
    expect(late.state.stop).toHaveBeenCalledTimes(1);
    late.state.handler?.({ payload: 'tracking' });
    expect(changed).not.toHaveBeenCalled();
  });
});
