import { describe, expect, it } from 'vitest';
import { createNavigationTiming } from './navigation-timing';

describe('navigation timing', () => {
  it('measures from begin to the first rows', () => {
    let time = 100;
    const timing = createNavigationTiming(() => time);
    timing.begin(0);
    time += 12;
    timing.firstRows(0);
    expect(timing.last(0)).toBe(12);
  });
  it('ignores first rows without a begin', () => {
    const timing = createNavigationTiming(() => 5);
    timing.firstRows(0);
    expect(timing.last(0)).toBeNull();
  });
  it('keeps the first measurement and tracks panes separately', () => {
    let time = 0;
    const timing = createNavigationTiming(() => time);
    timing.begin(0); timing.begin(1);
    time = 7; timing.firstRows(0);
    time = 50; timing.firstRows(0); timing.firstRows(1);
    expect(timing.last(0)).toBe(7);
    expect(timing.last(1)).toBe(50);
  });
  it('notifies subscribers when a measurement is recorded', () => {
    let time = 0;
    const timing = createNavigationTiming(() => time);
    let calls = 0;
    const off = timing.subscribe(() => { calls++; });
    timing.begin(0); time = 3; timing.firstRows(0); timing.firstRows(0);
    expect(calls).toBe(1);
    off();
  });
  it('a cancelled start cannot be consumed by a later unrelated paint', () => {
    let time = 0;
    const timing = createNavigationTiming(() => time);
    timing.begin(0); time = 4; timing.firstRows(0);
    timing.begin(0); // a no-op or failed navigation
    timing.cancel(0);
    time = 9000; timing.firstRows(0);
    expect(timing.last(0)).toBe(4);
  });
  it('cancel only touches its own pane and is harmless without a start', () => {
    let time = 0;
    const timing = createNavigationTiming(() => time);
    timing.cancel(0);
    timing.begin(1); timing.cancel(0); time = 6; timing.firstRows(1);
    expect(timing.last(1)).toBe(6);
  });
  it('counts from an explicit start such as the click of an open', () => {
    let time = 100;
    const timing = createNavigationTiming(() => time);
    timing.begin(0, 80); time = 130; timing.firstRows(0);
    expect(timing.last(0)).toBe(50);
  });
});
