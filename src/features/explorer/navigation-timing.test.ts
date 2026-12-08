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
});
