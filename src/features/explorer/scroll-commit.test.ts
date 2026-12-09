import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createScrollCommit, SCROLL_COMMIT_MS } from './scroll-commit';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('scroll commit', () => {
  it('waits 150 ms after the last push', () => {
    expect(SCROLL_COMMIT_MS).toBe(150);
  });

  it('commits a burst of pushes once, with the last value, after the last push', () => {
    const commit = vi.fn();
    const scroll = createScrollCommit<number>(commit);
    for (let value = 0; value < 30; value++) {
      scroll.push(value);
      vi.advanceTimersByTime(10);
    }
    // The last push was 10 ms ago.
    expect(commit).not.toHaveBeenCalled();
    vi.advanceTimersByTime(SCROLL_COMMIT_MS - 10 - 1);
    expect(commit).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(commit).toHaveBeenCalledTimes(1);
    expect(commit).toHaveBeenLastCalledWith(29);
    vi.advanceTimersByTime(SCROLL_COMMIT_MS * 10);
    expect(commit).toHaveBeenCalledTimes(1);
  });

  it('flush commits the pending value at once and only once', () => {
    const commit = vi.fn();
    const scroll = createScrollCommit<string>(commit);
    scroll.push('a');
    scroll.push('b');
    scroll.flush();
    expect(commit).toHaveBeenCalledTimes(1);
    expect(commit).toHaveBeenLastCalledWith('b');
    vi.advanceTimersByTime(SCROLL_COMMIT_MS * 10);
    scroll.flush();
    expect(commit).toHaveBeenCalledTimes(1);
  });

  it('flush with nothing pending commits nothing', () => {
    const commit = vi.fn();
    const scroll = createScrollCommit<number>(commit);
    scroll.flush();
    scroll.push(1);
    vi.advanceTimersByTime(SCROLL_COMMIT_MS);
    expect(commit).toHaveBeenCalledTimes(1);
    scroll.flush();
    expect(commit).toHaveBeenCalledTimes(1);
  });

  it('cancel drops the pending value', () => {
    const commit = vi.fn();
    const scroll = createScrollCommit<number>(commit);
    scroll.push(1);
    scroll.cancel();
    vi.advanceTimersByTime(SCROLL_COMMIT_MS * 10);
    scroll.flush();
    expect(commit).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('keeps one timer for a burst and honours another delay', () => {
    const commit = vi.fn();
    const scroll = createScrollCommit<number>(commit, 40);
    for (let value = 0; value < 5; value++) scroll.push(value);
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersByTime(39);
    expect(commit).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(commit).toHaveBeenCalledExactlyOnceWith(4);
  });

  it('a commit that pushes again starts a new wait', () => {
    const seen: number[] = [];
    const scroll = createScrollCommit<number>(value => { seen.push(value); if (value === 1) scroll.push(2); });
    scroll.push(1);
    scroll.flush();
    expect(seen).toEqual([1]);
    vi.advanceTimersByTime(SCROLL_COMMIT_MS);
    expect(seen).toEqual([1, 2]);
  });
});
