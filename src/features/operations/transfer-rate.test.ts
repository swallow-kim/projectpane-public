import { afterEach, describe, expect, it } from 'vitest';
import { setLanguage } from '../../shared/i18n';
import { formatRemaining, remainingSeconds, transferRate } from './transfer-rate';

describe('transfer rate', () => {
  afterEach(() => { setLanguage('ko'); });
  it('measures bytes per second over the samples', () => {
    expect(transferRate([{ at: 0, bytes: 0 }, { at: 1000, bytes: 5e6 }])).toBe(5e6);
  });
  it('needs two samples', () => {
    expect(transferRate([])).toBe(0);
    expect(transferRate([{ at: 0, bytes: 10 }])).toBe(0);
  });
  it('ignores samples older than two seconds', () => {
    expect(transferRate([{ at: 0, bytes: 0 }, { at: 5000, bytes: 1e9 }, { at: 6000, bytes: 1e9 + 4e6 }])).toBe(4e6);
    expect(transferRate([{ at: 0, bytes: 0 }, { at: 5000, bytes: 1e9 }])).toBe(0);
  });
  it('is never negative when the counter restarts', () => {
    expect(transferRate([{ at: 0, bytes: 900 }, { at: 1000, bytes: 100 }])).toBe(0);
  });
  it('estimates remaining seconds, null without a rate', () => {
    expect(remainingSeconds(100, 40, 20)).toBe(3);
    expect(remainingSeconds(1, 0, 0)).toBeNull();
    expect(remainingSeconds(100, 100, 20)).toBe(0);
  });
  it('formats seconds and rounds minutes up', () => {
    setLanguage('ko');
    expect(formatRemaining(45)).toBe('남은 시간 약 45초');
    expect(formatRemaining(130)).toBe('남은 시간 약 3분');
    expect(formatRemaining(60)).toBe('남은 시간 약 1분');
  });
  it('formats remaining time in English', () => {
    setLanguage('en');
    expect(formatRemaining(45)).toBe('About 45 s left');
  });
});
