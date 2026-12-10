import { expect, type Page } from '@playwright/test';

/** The fake time the clock is installed at, before any page loads. */
const CLOCK_INSTALLED = new Date('2026-12-01T09:00:00Z').getTime();
/**
 * The fake time a page starts at, paused. It lies well past the install time: the about:blank page holding the
 * clock before navigation keeps running in real time until the pause, and pausing at a time it has already passed
 * fails. Nothing runs on that page, so jumping ahead there changes nothing.
 */
export const CLOCK_START = CLOCK_INSTALLED + 60_000;

/**
 * Installs a page clock that stands still from the page's first script on: timers run only when the test moves
 * time (`runFor`, `fastForward`, `runUntil`). Pausing a running clock later with `pauseAt(Date.now() + margin)`
 * races the real time that passes between reading the page's time and pausing ("Cannot fast-forward to the past").
 */
export async function installPausedClock(page: Page) {
  await page.clock.install({ time: CLOCK_INSTALLED });
  await page.clock.pauseAt(CLOCK_START);
}

/**
 * Moves a paused clock forward in `step` ms steps until `ready` holds, so a page loads without running far ahead
 * of what it needs. Fails once `limit` ms of page time have passed without it.
 */
export async function runUntil(page: Page, ready: () => Promise<boolean>, { step = 10, limit = 5000 } = {}) {
  for (let passed = 0; !(await ready()); passed += step) {
    expect(passed, 'the page was not ready within the page time allowed').toBeLessThan(limit);
    await page.clock.runFor(step);
  }
}
