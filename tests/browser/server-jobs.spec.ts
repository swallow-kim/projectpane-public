import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { installProjects } from './p3-project-fixture';
import { answerNext, callsOf, changeJobs, endJobs, goOn, holdAnswers, holdReadings, installRemote, jobOutcomes, nothingComes, nothingRefused, remoteFault, remoteFile, remoteFolder, remoteReads, type RemoteWorld } from './remote-fixture';
import { openJobs } from './v2-ui-fixture';

// Jobs with servers are listed, watched and cancelled together with the copies and deletes of this PC.
const FOLDER = 'sftp://test-server/srv';
const WORLD: RemoteWorld = { list: [{ name: 'test-server', state: 'connected' }], folders: { [FOLDER]: [remoteFolder('site'), remoteFile('notes.txt')] } };
const UPLOAD = { id: 'upload-1', kind: 'upload', rootsTotal: 8, rootsCompleted: 3, bytesFound: 8 * 1024 * 1024 } as const;
const MIB = 1024 * 1024;

const tray = (page: Page) => page.getByRole('region', { name: '복사·삭제 작업', exact: true });
const running = (page: Page) => page.getByRole('group', { name: '상태 표시줄', exact: true });
async function openList(page: Page) {
  await openJobs(page);
  await tray(page).getByRole('button', { name: /^복사·삭제 작업/ }).click();
  return page.getByRole('dialog', { name: '작업 진행과 결과', exact: true });
}

/** Pane 1 shows the folder on the server. */
async function showServer(page: Page) {
  const address = page.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill(FOLDER);
  await address.press('Enter');
  await expect(page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByTitle('notes.txt', { exact: true })).toBeVisible();
}

test.afterEach(nothingRefused);

test('the status bar shows a transfer with its server, how far it is and how fast', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { ...WORLD, jobs: [UPLOAD] });
  await page.goto('/');
  await showServer(page);
  await expect(running(page)).toContainText('올리는 중 · test-server · 선택 항목 8개 중 3개');
  const bar = running(page).locator('.status-running progress');
  await expect(bar).toHaveAttribute('max', String(8 * MIB));
  await changeJobs(page, { bytesCopied: 2 * MIB, rootsCompleted: 4 });
  await expect(running(page)).toContainText(/선택 항목 8개 중 4개 · [\d.]+ MiB\/s/);
  await expect(bar).toHaveAttribute('value', String(2 * MIB));
  await endJobs(page);
  await expect(running(page)).not.toContainText('올리는 중');
});

test('a transfer can be cancelled, and tells why something was not copied', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { ...WORLD, jobs: [UPLOAD, { id: 'delete-1', kind: 'server_delete', status: 'succeeded', rootsTotal: 1, rootsCompleted: 1, entriesRemoved: 1234, counts: { changed: 1, skipped: 0, failed: 0, unknown: 0 } }] });
  await page.goto('/');
  await showServer(page);
  const list = await openList(page), jobs = list.getByRole('listitem');
  await expect(jobs).toHaveCount(2);
  await expect(jobs.first()).toContainText('영구 삭제 · test-server · 완료');
  await expect(jobs.first()).toContainText('지운 항목 1,234개');
  const upload = jobs.last();
  await expect(upload).toContainText('올리기 · test-server · 실행 중');
  await expect(upload).toContainText('복사한 크기 0 B / 전체 8 MiB');
  await expect(upload.getByRole('progressbar', { name: '올리기 진행' })).toBeVisible();
  await upload.getByRole('button', { name: '올리기 취소', exact: true }).click();
  await expect(upload).toContainText('취소됨');
  expect(await callsOf(page, 'cancel_transfer')).toEqual([{ id: 'upload-1' }]);
  await expect(upload.getByRole('button', { name: '올리기 취소', exact: true })).toHaveCount(0);

  await jobOutcomes(page, 'upload-1', [
    { source: 'C:\\Alpha\\a.txt', destination: 'sftp://test-server/srv/a.txt', status: 'changed', reason: null },
    { source: 'C:\\Alpha\\link', destination: null, status: 'skipped', reason: 'link_skipped' },
    { source: 'C:\\Alpha\\b.txt', destination: 'sftp://test-server/srv/b.txt', status: 'failed', reason: 'access_denied' },
  ]);
  await upload.getByRole('button', { name: '올리기 결과 보기', exact: true }).click();
  const results = list.getByRole('region', { name: '결과 페이지' }), items = results.getByRole('listitem');
  await expect(items).toHaveCount(3);
  await expect(items.nth(0)).toHaveText('올림: C:\\Alpha\\a.txt→ sftp://test-server/srv/a.txt');
  await expect(items.nth(1)).toContainText('건너뜀: C:\\Alpha\\link링크라서 복사하지 않았습니다');
  await expect(items.nth(2)).toContainText('실패: C:\\Alpha\\b.txt→ sftp://test-server/srv/b.txt권한이 없어 처리하지 못했습니다');
  await results.getByRole('button', { name: '문제 항목만', exact: true }).click();
  await expect(items).toHaveCount(2);
  expect(await callsOf(page, 'read_transfer_outcomes')).toEqual([{ id: 'upload-1', offset: 0, limit: 16, filter: 'all' }, { id: 'upload-1', offset: 0, limit: 16, filter: 'problems' }]);
});

test('copies that are short of something, and those nobody knows about, are among the problems', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { ...WORLD, jobs: [{ ...UPLOAD, status: 'failed', rootsCompleted: 8, counts: { changed: 3, skipped: 0, failed: 1, unknown: 1 } }] });
  await page.goto('/');
  await showServer(page);
  const list = await openList(page);
  await jobOutcomes(page, 'upload-1', [
    { source: 'C:\\Alpha\\a.txt', destination: `${FOLDER}/a.txt`, status: 'changed', reason: null },
    { source: 'C:\\Alpha\\log.txt', destination: `${FOLDER}/log.txt`, status: 'changed', reason: 'source_grew' },
    { source: 'C:\\Alpha\\run.sh', destination: `${FOLDER}/run.sh`, status: 'changed', reason: 'not_all_kept' },
    { source: 'C:\\Alpha\\b.txt', destination: `${FOLDER}/b.txt`, status: 'unknown', reason: 'remote_disconnected' },
    { source: `${FOLDER}/.projectpane-0123.part`, destination: null, status: 'failed', reason: 'part_left' },
  ]);
  await list.getByRole('button', { name: '올리기 결과 보기', exact: true }).click();
  const results = list.getByRole('region', { name: '결과 페이지' }), items = results.getByRole('listitem');
  await expect(items).toHaveCount(5);
  await results.getByRole('button', { name: '문제 항목만', exact: true }).click();
  await expect(items).toHaveText([
    `올림: C:\\Alpha\\log.txt→ ${FOLDER}/log.txt복사하는 동안 원본이 커졌습니다. 사본에는 처음 본 크기까지만 있습니다.`,
    `올림: C:\\Alpha\\run.sh→ ${FOLDER}/run.sh내용은 복사했지만 권한이나 수정 시각을 그대로 옮기지 못했습니다.`,
    `확인 필요: C:\\Alpha\\b.txt→ ${FOLDER}/b.txt서버와 연결이 끊어졌습니다.`,
    `실패: ${FOLDER}/.projectpane-0123.part쓰다 만 임시 파일을 지우지 못해 위 경로에 남아 있습니다. 그곳에 쓰고 있는 다른 전송이 없으면 이 파일만 지워도 됩니다.`,
  ]);
});

for (const { held, button, meanwhile } of [
  { held: 'read_transfer_outcomes', button: '삭제 결과 보기', meanwhile: 'the results of another one are read' },
  { held: 'cancel_transfer', button: '삭제 취소', meanwhile: 'another one is being cancelled' },
]) test(`a job that ends while ${meanwhile} is seen at once`, async ({ page }) => {
  await installProjects(page);
  // Without it the lists are read again every half second, which hides what was missed.
  await page.addInitScript(() => Reflect.set(window, 'p3Push', { watch: true, operations: true, copyJobs: true }));
  await installRemote(page, { ...WORLD, jobs: [UPLOAD, { id: 'delete-1', kind: 'server_delete', rootsTotal: 1 }] });
  await page.goto('/');
  await showServer(page);
  const list = await openList(page), upload = list.getByRole('listitem').filter({ hasText: '올리기 · test-server' });
  await expect(upload).toContainText('실행 중');
  await holdAnswers(page, held);
  await list.getByRole('button', { name: button, exact: true }).click();
  await page.evaluate(() => {
    Object.assign(Reflect.get(window, 'remote').jobs[0], { status: 'succeeded', rootsCompleted: 8 });
    Reflect.get(window, 'p3Emit')('projectpane-copy-jobs', null);
  });
  await expect(upload).toContainText('올리기 · test-server · 완료');
  await answerNext(page);
  await expect(list.getByRole('button', { name: '삭제 결과 보기', exact: true })).toBeEnabled();
  await expect(upload).toContainText('올리기 · test-server · 완료');
});

test('results come in pages, and a job that failed as a whole says why', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { ...WORLD, jobs: [{ ...UPLOAD, id: 'download-1', kind: 'download' }] });
  await page.goto('/');
  await showServer(page);
  const list = await openList(page);
  await endJobs(page, { status: 'failed', rootsCompleted: 1, counts: { changed: 17, skipped: 0, failed: 0, unknown: 0 }, failure: { code: 'remote_disconnected' } });
  await expect(list.getByRole('listitem')).toContainText('내려받기 · test-server · 일부 완료 · 실패');
  await expect(list.getByRole('listitem')).toContainText('서버와 연결이 끊어졌습니다.');
  await jobOutcomes(page, 'download-1', Array.from({ length: 17 }, (_, index) => ({ source: `${FOLDER}/${index}.txt`, destination: `C:\\Alpha\\${index}.txt`, status: 'changed' as const, reason: null })));
  await list.getByRole('button', { name: '내려받기 결과 보기', exact: true }).click();
  const results = list.getByRole('region', { name: '결과 페이지' });
  await expect(results.getByRole('listitem')).toHaveCount(16);
  await results.getByRole('button', { name: '다음 결과', exact: true }).click();
  await expect(results.getByRole('listitem')).toHaveText(['내려받음: sftp://test-server/srv/16.txt→ C:\\Alpha\\16.txt']);
  await expect(results.getByRole('button', { name: '다음 결과', exact: true })).toBeDisabled();
});

test('a list that cannot be read leaves the other one as it is', async ({ page }) => {
  await installOperations(page);
  await installRemote(page, { ...WORLD, jobs: [UPLOAD] });
  await page.goto('/');
  const files = page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
  await expect(files).toHaveAttribute('aria-busy', 'false');
  await files.press('Control+v');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(1);
  await showServer(page);
  const list = await openList(page);
  await expect(list.getByRole('listitem')).toHaveCount(2);
  await remoteFault(page, 'list_transfers', 'io_error');
  await page.evaluate(() => { for (const job of Reflect.get(window, 'p4CopyJobs').values()) Object.assign(job, { status: 'succeeded', counts: { changed: 5, skipped: 0, failed: 0, unknown: 0 }, rootsCompleted: 1 }); });
  await expect(list.getByRole('alert')).toContainText('복사·삭제 작업 상태 조회');
  await expect(list.getByRole('listitem').filter({ hasText: '완료 5' })).toHaveCount(1);
  await expect(list.getByRole('listitem').filter({ hasText: '올리기 · test-server · 실행 중' })).toHaveCount(1);
  await remoteFault(page, 'list_transfers');
  await expect(list.getByRole('alert')).toHaveCount(0);
});

test('a folder on a server is read again when a job has ended', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { ...WORLD, jobs: [UPLOAD] });
  await page.goto('/');
  await showServer(page);
  const files = page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
  await page.evaluate(([folder, entry]) => { const { folders } = Reflect.get(window, 'remote'); folders[folder] = [...folders[folder], entry]; }, [FOLDER, remoteFile('new.txt')] as const);
  await expect(files.getByTitle('new.txt', { exact: true })).toHaveCount(0);
  await endJobs(page);
  await expect(files.getByTitle('new.txt', { exact: true })).toBeVisible();
});

test('a job that ends while the folder is read is seen too', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { ...WORLD, jobs: [UPLOAD, { ...UPLOAD, id: 'upload-2' }] });
  await page.goto('/');
  await showServer(page);
  const files = page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
  const end = (id: string, name: string) => page.evaluate(([folder, id, entry]) => {
    const { folders, jobs } = Reflect.get(window, 'remote');
    folders[folder] = [...folders[folder], entry];
    Object.assign(jobs.find((job: { id: string }) => job.id === id), { status: 'succeeded', rootsCompleted: 1 });
    Reflect.get(window, 'p3Emit')('projectpane-copy-jobs', null);
  }, [FOLDER, id, remoteFile(name)] as const);
  await holdReadings(page);
  const reads = (await remoteReads(page)).length;
  await end(UPLOAD.id, 'first.txt');
  await expect.poll(async () => (await remoteReads(page)).length).toBe(reads + 1);
  await end('upload-2', 'second.txt');
  await expect(running(page)).not.toContainText('올리는 중');
  await nothingComes(page);
  await goOn(page);
  await expect(files.getByTitle('second.txt', { exact: true })).toBeVisible();
  // That is all: nothing else has changed.
  await nothingComes(page);
  expect(await remoteReads(page)).toHaveLength(reads + 2);
});

test('nobody asks for jobs with servers before a folder on one is shown', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { ...WORLD, jobs: [UPLOAD] });
  await page.goto('/');
  const asked = (command: string) => page.evaluate(command => (Reflect.get(window, 'p3Calls') as { command: string }[]).filter(call => call.command === command).length, command);
  const listed = () => page.evaluate(() => (Reflect.get(window, 'remote').calls as [string][]).filter(([command]) => command === 'list_transfers').length);
  // The jobs of this PC are asked for every five seconds here, as the core pushes nothing.
  await expect.poll(() => asked('list_copy_jobs'), { timeout: 10_000 }).toBeGreaterThan(1);
  expect(await listed()).toBe(0);
  await showServer(page);
  await expect(running(page)).toContainText('올리는 중 · test-server');
  expect(await listed()).toBeGreaterThan(0);
});

const closing = (page: Page) => page.getByRole('dialog', { name: '파일 작업을 마친 뒤 닫기', exact: true });
const choices = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { choice: string } }[]).filter(({ command }) => command === 'operation_close_choice').map(({ args }) => args.choice));
/** The app was to close, and what it cancelled for that has left a file on the server that is not whole. */
async function closeUnclear(page: Page) {
  await installProjects(page);
  const ended = { ...UPLOAD, status: 'cancelled', rootsCompleted: 8 } as const;
  await installRemote(page, { ...WORLD, jobs: [
    { ...ended, id: 'upload-0', counts: { changed: 0, skipped: 0, failed: 1, unknown: 0 } }, { ...ended, counts: { changed: 1, skipped: 0, failed: 18, unknown: 0 } }, { ...ended, id: 'upload-2', status: 'succeeded', counts: { changed: 1, skipped: 0, failed: 0, unknown: 0 } },
  ] });
  await page.goto('/');
  await showServer(page);
  await jobOutcomes(page, 'upload-0', [{ source: 'C:\\Alpha\\old.txt', destination: null, status: 'failed', reason: 'access_denied' }]);
  await jobOutcomes(page, 'upload-1', [
    { source: 'C:\\Alpha\\a.txt', destination: `${FOLDER}/a.txt`, status: 'changed', reason: null },
    ...Array.from({ length: 17 }, (_, index) => ({ source: `C:\\Alpha\\${index}.txt`, destination: null, status: 'failed' as const, reason: 'access_denied' as const })),
    { source: 'C:\\Alpha\\big.iso', destination: `${FOLDER}/big.iso`, status: 'failed', reason: 'partly_written' },
  ]);
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('servers_unclear'));
  await expect(closing(page)).toContainText('서버에 덜 써진 파일이 남았거나 어떻게 되었는지 알 수 없는 항목이 있습니다. 어느 것인지는 작업 결과에 나오며, 앱을 닫으면 볼 수 없습니다.');
  await expect(closing(page).getByRole('button')).toHaveText(['그대로 닫기', '결과 보기']);
}

test('closing waits while a file on a server is not whole, and shows which one it is', async ({ page }) => {
  await closeUnclear(page);
  await expect(closing(page).getByRole('button', { name: '결과 보기', exact: true })).toBeFocused();
  await closing(page).getByRole('button', { name: '결과 보기', exact: true }).click();
  await expect(closing(page)).toHaveCount(0);
  expect(await choices(page)).toEqual(['continue']);
  const list = page.getByRole('dialog', { name: '작업 진행과 결과', exact: true }), results = list.getByRole('region', { name: '결과 페이지' });
  await expect(results.getByRole('listitem').last()).toHaveText(`실패: C:\\Alpha\\big.iso→ ${FOLDER}/big.iso원래 파일에 직접 쓰다가 멈춰 서버의 파일이 덜 써진 채 남았습니다. 다시 올려 덮어쓰세요.`);
  await expect(results.getByRole('button', { name: '문제 항목만', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await results.getByRole('button', { name: '처음 결과', exact: true }).click();
  await expect(results.getByRole('listitem')).toHaveCount(16);
  await expect(results.getByRole('listitem').first()).toContainText('C:\\Alpha\\0.txt');
  // It can be asked once more, also when the window hears that it stays open before the choice is answered.
  await list.getByRole('button', { name: '닫기', exact: true }).click();
  await expect(list).toHaveCount(0);
  await page.evaluate(() => { Reflect.get(window, 'p3HoldCloseReply')(); Reflect.get(window, 'p3OperationClose')('servers_unclear'); });
  await closing(page).getByRole('button', { name: '결과 보기', exact: true }).click();
  await expect.poll(() => choices(page)).toEqual(['continue', 'continue']);
  await page.evaluate(() => { Reflect.get(window, 'p3OperationClose')('open'); Reflect.get(window, 'p3ReleaseCloseReply')(); });
  await expect(results.getByRole('listitem').last()).toContainText('big.iso');
});

test('the app closes all the same, or stays open without the results, when somebody wants that', async ({ page }) => {
  await closeUnclear(page);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('servers_unclear'));
  await closing(page).getByRole('button', { name: '그대로 닫기', exact: true }).click();
  await expect(closing(page)).toContainText('작업 종료를 기다리고 있습니다');
  expect(await choices(page)).toEqual(['continue', 'exit_without_results']);
});

test('closing the app while a transfer runs asks as it does for a copy', async ({ page }) => {
  await installOperations(page);
  await installRemote(page, { ...WORLD, jobs: [UPLOAD] });
  await page.goto('/');
  await showServer(page);
  await expect(running(page)).toContainText('올리는 중 · test-server');
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('deciding'));
  await expect(page.getByRole('dialog', { name: '파일 작업을 마친 뒤 닫기', exact: true })).toBeVisible();
});
