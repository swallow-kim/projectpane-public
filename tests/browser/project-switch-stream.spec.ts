import { expect, test, type Page } from '@playwright/test';
import { installProjects, type StreamOptions } from './p3-project-fixture';

// A project switch with listings that arrive the way the desktop backend sends
// them: a delayed start with a partly filled first page, progress reads that
// grow the total, and the rows around a far scroll index answered later than
// the top. Every animation frame from the click until the panes settle is
// sampled; none may show blank or placeholder rows, rows of the wrong project,
// or the top of a folder whose saved place is further down.

const SAVED = [0, 1200, 0, 1200] as const;
const COLUMNS = { alpha: 60, beta: 40 } as const;
const INITIAL = { alpha: 'A', beta: 'B' } as const;
type ProjectId = keyof typeof COLUMNS;

const savedWorkspace = (project: ProjectId) => ({ layout: 4, columns: COLUMNS[project], rows: 50, activePane: 0, tallSide: 'left',
  panes: [0, 1, 2, 3].map(pane => ({ id: `pane-${pane}`, activeTabId: `${project}-tab-${pane}`, tabs: [{
    id: `${project}-tab-${pane}`, path: { kind: 'relative', value: `p${pane}` }, view: { sort: 'name', direction: 'asc', foldersFirst: true, filter: '' },
    scroll: { entryId: SAVED[pane] ? `${INITIAL[project]}p${pane}-${SAVED[pane]}` : null, index: SAVED[pane], intraRowOffset: 0 } }] })) });

const STREAM: StreamOptions = { rows: 3000, startDelayMs: 40, firstPageRows: 20, step: 512, progressDelayMs: 20,
  readDelayMs: 20, farFrom: 512, farDelayMs: 80, workspaces: { alpha: savedWorkspace('alpha'), beta: savedWorkspace('beta') } };

type PaneSample = { pane: number; real: number; placeholders: number; topIndex: number; top: string | null; labels: string[]; headerTop: number | null; holes: number[]; status: string };
type Frame = { t: number; selected: string | null; grid: string; panes: PaneSample[] };

const rowName = (project: ProjectId, pane: number, index: number) => `${INITIAL[project]}p${pane}-file-${String(index).padStart(4, '0')}.txt`;
const list = (page: Page, pane: number) => page.getByRole('listbox', { name: `패널 ${pane + 1} 파일 목록`, exact: true });
const status = (page: Page, pane: number) => page.getByRole('region', { name: `패널 ${pane + 1}`, exact: true }).locator('.pane-status > [role=status]').first();
const projectTab = (page: Page, name: string) => page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name, exact: true });

// Waits until every pane lists its folder in full and shows the saved rows.
async function settled(page: Page, project: ProjectId) {
  for (const pane of [0, 1, 2, 3]) {
    await expect(status(page, pane)).toContainText('조회 완료');
    await expect(list(page, pane).getByRole('option').filter({ hasText: rowName(project, pane, SAVED[pane]) })).toBeVisible();
  }
}

async function record(page: Page) {
  await page.evaluate(() => {
    const frames: unknown[] = [];
    Object.assign(window, { switchFrames: frames, switchRecording: true });
    const sample = () => {
      const panes = [...document.querySelectorAll<HTMLElement>('section[data-pane]')].filter(section => !section.hidden).map(section => {
        const scroller = section.querySelector<HTMLElement>('.file-list');
        const rows = [...section.querySelectorAll<HTMLElement>('.file-row')];
        const real = rows.filter(row => row.dataset.entryId);
        const topIndex = scroller ? Math.floor(scroller.scrollTop / 26) : -1;
        const top = real.find(row => Number(row.getAttribute('aria-posinset')) === topIndex + 1)?.querySelector('.file-name')?.textContent ?? null;
        const heading = section.querySelector<HTMLElement>('.column-heading');
        return { pane: Number(section.dataset.pane), real: real.length, topIndex, top, headerTop: heading ? heading.getBoundingClientRect().top : null,
          placeholders: rows.filter(row => !row.dataset.entryId && /불러오는 중|Loading/.test(row.textContent ?? '')).length,
          holes: rows.filter(row => !row.dataset.entryId).map(row => Number(row.getAttribute('aria-posinset')) - 1),
          status: section.querySelector('.pane-status > [role=status]')?.textContent ?? '',
          labels: [...new Set(real.map(row => (row.dataset.entryId ?? '').split('-')[0]))] };
      });
      frames.push({ t: performance.now(),
        selected: document.querySelector('[role=tablist][aria-label="프로젝트"] [role=tab][aria-selected=true]')?.getAttribute('data-project-id') ?? null,
        grid: document.querySelector<HTMLElement>('.panes')?.style.gridTemplateColumns ?? '', panes });
      if (Reflect.get(window, 'switchRecording')) requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
}

async function stopRecording(page: Page): Promise<Frame[]> {
  // A few more frames after the panes settled, so a late jump would be caught.
  await page.waitForTimeout(400);
  return page.evaluate(() => { Reflect.set(window, 'switchRecording', false); return Reflect.get(window, 'switchFrames') as Frame[]; });
}

function checkFrames(frames: readonly Frame[], from: ProjectId, to: ProjectId) {
  expect(frames.length).toBeGreaterThan(5);
  expect(frames[0].selected).toBe(from);
  expect(frames.at(-1)?.selected).toBe(to);
  const swap = frames.findIndex(frame => frame.selected === to);
  // The tab strip changes once, and never back.
  expect(frames.slice(swap).every(frame => frame.selected === to)).toBe(true);
  const headers = frames[0].panes.map(pane => pane.headerTop);
  // The recording runs until every listing has completed, so its last step is checked too.
  for (const pane of frames[frames.length - 1].panes) expect(pane.status).toContain('조회 완료');
  expect(headers.every(top => top !== null)).toBe(true);
  for (const [index, frame] of frames.entries()) {
    const shown = frame.selected as ProjectId;
    const where = `frame ${index} (${(frame.t - frames[0].t).toFixed(0)} ms, ${shown})`;
    // Layout, tab strip and lists belong to the same project in every frame.
    expect(frame.grid, where).toContain(`${COLUMNS[shown]}fr`);
    expect(frame.panes.map(pane => pane.pane), where).toEqual([0, 1, 2, 3]);
    for (const pane of frame.panes) {
      const at = `${where} pane ${pane.pane + 1} ${JSON.stringify(pane)}`;
      // No notice takes room in the list: the column titles never move.
      expect(pane.headerTop, at).toBe(headers[pane.pane]);
      // Every pane showed rows before the click, so it never goes blank or shows placeholders,
      // also when the listing completes and the backend sorts it as a new revision.
      expect(pane.real, at).toBeGreaterThan(0);
      expect(pane.placeholders, at).toBe(0);
      expect(pane.labels, at).toEqual([`${INITIAL[shown]}p${pane.pane}`]);
      // The rows are the ones at the saved place, never the top of a folder saved further down.
      expect(pane.topIndex, at).toBe(SAVED[pane.pane]);
      expect(pane.top, at).toBe(rowName(shown, pane.pane, SAVED[pane.pane]));
    }
  }
}

test.describe('project switch with streamed listings', () => {
  test.setTimeout(60_000);

  test('the previous project stays until the next one shows its saved rows, on the first and later visits', async ({ page }) => {
    await installProjects(page, false, false, false, 1, 2, STREAM);
    await page.goto('/');
    await expect(projectTab(page, 'Alpha')).toHaveAttribute('aria-selected', 'true');
    await settled(page, 'alpha');

    for (const [from, to, name] of [['alpha', 'beta', 'Beta'], ['beta', 'alpha', 'Alpha'], ['alpha', 'beta', 'Beta']] as const) {
      await record(page);
      await projectTab(page, name).click();
      await expect(projectTab(page, name)).toHaveAttribute('aria-selected', 'true');
      await settled(page, to);
      checkFrames(await stopRecording(page), from, to);
    }
  });

  test('a pane whose listing never answers is shown after the wait with an empty list and a reading status', async ({ page }) => {
    await installProjects(page, false, false, false, 1, 2, { ...STREAM, never: ['C:\\Beta\\p3'] });
    await page.goto('/');
    await settled(page, 'alpha');
    await record(page);
    const clicked = await page.evaluate(() => performance.now());
    await projectTab(page, 'Beta').click();
    await expect(projectTab(page, 'Beta')).toHaveAttribute('aria-selected', 'true');
    for (const pane of [0, 1, 2]) await expect(list(page, pane).getByRole('option').filter({ hasText: rowName('beta', pane, SAVED[pane]) })).toBeVisible();
    await expect(status(page, 3)).toContainText('읽는 중');
    const frames = await stopRecording(page);
    const swap = frames.find(frame => frame.selected === 'beta');
    if (!swap) throw new Error('The switch never happened');
    // The switch waited for the cap, not for the pane that never answers.
    expect(swap.t - clicked).toBeGreaterThanOrEqual(300);
    expect(swap.t - clicked).toBeLessThan(2000);
    for (const frame of frames.filter(value => value.selected === 'beta')) {
      const stuck = frame.panes.find(pane => pane.pane === 3);
      expect(stuck?.real).toBe(0);
      expect(stuck?.placeholders).toBe(0);
      for (const pane of frame.panes) expect(pane.headerTop).toBe(frames[0].panes[pane.pane].headerTop);
      for (const pane of frame.panes.filter(value => value.pane !== 3)) {
        expect(pane.placeholders).toBe(0);
        if (pane.real > 0) expect(pane.top).toBe(rowName('beta', pane.pane, SAVED[pane.pane]));
      }
    }
    await expect(list(page, 3).getByRole('option')).toHaveCount(0);
  });
});
