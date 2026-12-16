import { expect, type Locator, type Page } from '@playwright/test';

// Where the version 2 window keeps the controls that earlier versions had in
// the header and in each pane's toolbar. Specs reach them through these
// helpers, so a spec says what it does and not where the control sits.

const either = (korean: string, english: string) => new RegExp(`^(${korean}|${english})$`);

/** Before the page loads: panes get the 100,000-row synthetic tab that only tests use. */
export async function useSyntheticTab(page: Page) {
  await page.addInitScript(() => { Reflect.set(window, '__projectpaneTest', { syntheticTab: true }); });
}

/** The "More" button of the top bar. Its name is the same with and without the jobs dot. */
export const moreButton = (page: Page) => page.getByRole('button', { name: either('더 보기', 'More') });
const MORE = {
  settings: either('설정', 'Settings'),
  favorites: either('즐겨찾기 관리', 'Manage favorites'),
  jobs: either('작업 기록', 'Jobs'),
  help: either('도움말', 'Help'),
} as const;
export async function openMore(page: Page, item: keyof typeof MORE) {
  await moreButton(page).click();
  await page.getByRole('menu', { name: either('더 보기', 'More') }).getByRole('menuitem', { name: MORE[item] }).click();
}
export const settingsDialog = (page: Page) => page.getByRole('dialog', { name: either('설정', 'Settings') });
export async function openSettings(page: Page) {
  await openMore(page, 'settings');
  await expect(settingsDialog(page)).toBeVisible();
  return settingsDialog(page);
}
export async function closeSettings(page: Page) {
  await settingsDialog(page).getByRole('button', { name: either('닫기', 'Close') }).click();
  await expect(settingsDialog(page)).toHaveCount(0);
}
/** The language selector, which is in Settings. */
export const languageSelect = (page: Page) => page.getByRole('combobox', { name: /언어 \/ Language|Language \/ 언어/ });
/** Chooses the language in Settings and closes Settings again. */
export async function chooseLanguage(page: Page, value: 'ko' | 'en') {
  await openSettings(page);
  await languageSelect(page).selectOption(value);
  await closeSettings(page);
}

/** The search-like button that opens the quick palette. */
export const findButton = (page: Page) => page.getByRole('button', { name: /^(프로젝트, 폴더, 명령 찾기|Find projects, folders, commands) · Ctrl\+Shift\+P$/ });

/** The top bar's update button, which opens the update dialog and checks. */
export const updateButton = (page: Page) => page.locator('.top-tools').getByRole('button', { name: either('업데이트 확인|새 업데이트', 'Check for updates|Update available') });

/** The panel with the job lists, opened from the More menu. */
export const jobsPanel = (page: Page) => page.locator('.jobs-panel');
export async function openJobs(page: Page) {
  await expect(moreButton(page)).toBeVisible();
  if (await jobsPanel(page).getAttribute('data-open') !== 'true') await openMore(page, 'jobs');
  await expect(jobsPanel(page)).toHaveAttribute('data-open', 'true');
}

const projectTab = (page: Page) => page.getByRole('tablist', { name: either('프로젝트', 'Projects') }).getByRole('tab', { selected: true });
const TAB_MENU: Record<string, RegExp> = {
  '프로젝트 편집': either('편집', 'Edit'), 'Edit project': either('편집', 'Edit'),
  '복제': either('복제', 'Duplicate'), 'Duplicate': either('복제', 'Duplicate'),
  '목록에서 제거': either('목록에서 제거', 'Remove from list'), 'Remove from list': either('목록에서 제거', 'Remove from list'),
};
const LAYOUT_MENU: Record<string, RegExp> = {
  '현재 상태를 프리셋으로 저장': either('프리셋 저장', 'Save preset'), 'Save current layout as preset': either('프리셋 저장', 'Save preset'),
  '프리셋 복원': either('프리셋 복원', 'Restore preset'), 'Restore preset': either('프리셋 복원', 'Restore preset'),
  '프리셋 삭제': either('프리셋 삭제', 'Delete preset'), 'Delete preset': either('프리셋 삭제', 'Delete preset'),
};
export const layoutMenuButton = (page: Page) => page.getByRole('button', { name: either('프리셋', 'Preset') });
/** The preset menu's item for a preset action, with the menu open. */
export async function openLayoutMenu(page: Page) {
  await layoutMenuButton(page).click();
  const menu = page.getByRole('menu', { name: either('프리셋', 'Preset') });
  await expect(menu).toBeVisible();
  return menu;
}
export const presetItem = (menu: Locator, action: string) => menu.getByRole('menuitem', { name: LAYOUT_MENU[action]! });
/**
 * Starts a project action by the name its dialog has: creating from the [+]
 * button, editing, duplicating and removing from the selected tab's menu, and
 * the preset actions from the preset menu.
 */
export async function projectAction(page: Page, name: string) {
  if (name === '새 프로젝트' || name === 'New project') { await page.getByRole('button', { name, exact: true }).click(); return; }
  const tabItem = TAB_MENU[name];
  if (tabItem) {
    await projectTab(page).click({ button: 'right' });
    await page.getByRole('menu', { name: /(프로젝트 메뉴|project menu)$/ }).getByRole('menuitem', { name: tabItem }).click();
    return;
  }
  await presetItem(await openLayoutMenu(page), name).click();
}
/** The dialog of a project action. */
export const projectDialog = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });

/** The pane's list has a selection and file actions are available. */
export async function expectFileActionsReady(page: Page, pane = 1) {
  await expect(page.getByRole('button', { name: either(`패널 ${pane} 이름 변경`, `Pane ${pane} Rename`) })).toBeEnabled();
}
/** Opens the copy or move dialog for the pane's selection, from the file menu. */
export async function openTransferDialog(page: Page, kind: 'copy' | 'move', pane = 1) {
  const list = page.getByRole('listbox', { name: either(`패널 ${pane} 파일 목록`, `Pane ${pane} file list`) });
  // A selected row that is already on screen: scrolling the list to reach another one would close the menu.
  const selected = list.locator('[role=option][aria-selected=true]');
  await expect(selected.first()).toBeAttached();
  const shown = await list.evaluate(element => {
    const outer = element.getBoundingClientRect();
    return [...element.querySelectorAll('[role=option][aria-selected=true]')].findIndex(row => { const box = row.getBoundingClientRect(); return box.top >= outer.top && box.bottom <= outer.bottom; });
  });
  await selected.nth(Math.max(0, shown)).click({ button: 'right' });
  await page.getByRole('menu', { name: either('파일 작업 메뉴', 'File actions') })
    .getByRole('menuitem', { name: kind === 'copy' ? either('복사\\.\\.\\.', 'Copy to\\.\\.\\.') : either('이동\\.\\.\\.', 'Move to\\.\\.\\.') }).click();
}

/** Sorts by a column the way a user does: its title sorts ascending first, then flips. */
export const columnTitle = (pane: Locator, name: string) => pane.locator('.column-heading').getByRole('button', { name: new RegExp(`^${name}(,|$)`) });
/** Switches "Folders first" from the column titles' menu. */
export async function toggleFoldersFirst(page: Page, pane: Locator) {
  await pane.locator('.column-heading').click({ button: 'right', position: { x: 4, y: 4 } });
  await page.getByRole('menuitemcheckbox', { name: either('폴더 우선', 'Folders first') }).click();
}

/** A notice of the status bar, by part of its text. */
export const statusNotice = (page: Page, text: string | RegExp) => page.locator('.status-bar .notice').filter({ hasText: text });
