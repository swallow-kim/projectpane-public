import { expect, it, vi } from 'vitest';
import { bindMouseNavigation } from './mouse-navigation';

function fixture(pane: number | null = 1, ready = true) {
  const host = new EventTarget();
  const target = pane === null ? null : { closest: (selector: string) => selector === '[data-pane]' ? { dataset: { pane: String(pane) } } : null };
  const page = { elementFromPoint: vi.fn(() => target as unknown as Element | null) };
  const travel = vi.fn();
  const binding = bindMouseNavigation(host as Window, page, travel, () => ready);
  const fire = (type: string, button: number) => {
    const event = Object.assign(new Event(type, { cancelable: true }), { button, clientX: 5, clientY: 6 });
    host.dispatchEvent(event);
    return event;
  };
  return { binding, travel, page, fire };
}

it('button 3 goes back in the pane under the pointer', () => {
  const f = fixture(1);
  f.fire('mouseup', 3);
  expect(f.page.elementFromPoint).toHaveBeenCalledWith(5, 6);
  expect(f.travel).toHaveBeenCalledTimes(1);
  expect(f.travel).toHaveBeenCalledWith(1, -1);
});

it('button 4 goes forward', () => {
  const f = fixture(1);
  f.fire('mouseup', 4);
  expect(f.travel).toHaveBeenCalledWith(1, 1);
});

it('pointer outside every pane uses null', () => {
  const f = fixture(null);
  f.fire('mouseup', 3);
  expect(f.travel).toHaveBeenCalledWith(null, -1);
});

it('mousedown, mouseup and auxclick are all default-prevented for buttons 3 and 4', () => {
  const f = fixture(1);
  for (const button of [3, 4]) {
    const events = ['mousedown', 'mouseup', 'auxclick'].map(type => f.fire(type, button));
    expect(events.map(event => event.defaultPrevented)).toEqual([true, true, true]);
  }
  expect(f.travel).toHaveBeenCalledTimes(2);
});

it('not ready still prevents the default', () => {
  const f = fixture(1, false);
  const event = f.fire('mouseup', 3);
  expect(f.travel).not.toHaveBeenCalled();
  expect(event.defaultPrevented).toBe(true);
});

it('other buttons are untouched', () => {
  const f = fixture(1);
  for (const button of [0, 1, 2]) for (const type of ['mousedown', 'mouseup', 'auxclick']) expect(f.fire(type, button).defaultPrevented).toBe(false);
  expect(f.travel).not.toHaveBeenCalled();
});

it('dispose removes every listener', () => {
  const f = fixture(1);
  f.binding.dispose();
  const event = f.fire('mouseup', 3);
  expect(f.travel).not.toHaveBeenCalled();
  expect(event.defaultPrevented).toBe(false);
});
