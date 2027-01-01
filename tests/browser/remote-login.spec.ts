import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { endLogin, installRemote, nextLogin, remoteCalls, remoteFault } from './remote-fixture';

const added = { name: 'web-01', host: 'web-01.example.com', port: 22, user: 'deploy', startPath: '', auth: { kind: 'auto' } };
const dialog = (page: Page) => page.getByRole('dialog', { name: '서버 추가', exact: true });
const login = (page: Page) => page.getByRole('dialog', { name: 'web-01에 로그인', exact: true });
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });

async function openDialog(page: Page) {
  await installProjects(page);
  await installRemote(page);
  await page.goto('/');
  await addServer(page);
}
async function addServer(page: Page) {
  await page.getByRole('button', { name: /프로젝트, 폴더, 명령 찾기/ }).click();
  await page.keyboard.type('서버 추가');
  await page.keyboard.press('Enter');
  await expect(dialog(page)).toBeVisible();
}
async function fill(page: Page) {
  await expect(dialog(page).getByLabel('주소')).toBeFocused();
  await page.keyboard.type('web-01.example.com');
  await dialog(page).getByLabel('사용자').fill('deploy');
}
/** Without those for the list of servers, which the palette asks for because of the favorites on them. */
const asked = async (page: Page) => (await remoteCalls(page)).filter(([command]) => command !== 'list_servers');
const names = async (page: Page) => (await asked(page)).map(([command]) => command);
/** Lets everything that has happened reach the screen. */
const settle = (page: Page) => page.evaluate(() => new Promise<void>(resolve => { requestAnimationFrame(() => requestAnimationFrame(() => resolve())); }));
/** Every text the page holds, for looking whether a password is still somewhere. */
const holds = (page: Page, text: string) => page.evaluate(text => document.documentElement.outerHTML.includes(text) || [...document.querySelectorAll('input')].some(input => input.value.includes(text)), text);

test('a server is added with the name of its address', async ({ page }) => {
  await openDialog(page);
  await expect(dialog(page)).toHaveAccessibleDescription('~/.ssh/config에 있는 서버는 추가하지 않아도 목록에 나옵니다. 단, 이름이 영문, 숫자, 점, 밑줄, 하이픈으로만 된 서버만 나옵니다.');
  await expect(button(page, '추가')).toBeDisabled();
  await fill(page);
  await expect(dialog(page).getByLabel('표시 이름')).toHaveValue('web-01');
  await page.keyboard.press('Enter');
  await expect(dialog(page)).toBeHidden();
  expect(await asked(page)).toEqual([['save_server', { server: added, replace: false }]]);
});

test('every field is saved, and a wrong one says what is wrong', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  const field = (name: string) => dialog(page).getByLabel(name, { exact: true });
  await field('포트').fill('70000');
  await expect(field('포트')).toHaveAttribute('aria-invalid', 'true');
  await expect(field('포트')).toHaveAccessibleDescription('1~65535');
  await expect(button(page, '추가')).toBeDisabled();
  await field('포트').fill('2222');
  await field('표시 이름').fill('shop');
  await field('처음 열 폴더').fill('/var/www/한글');
  await dialog(page).getByRole('radio', { name: /다른 키 파일/ }).check();
  await expect(button(page, '추가')).toBeDisabled();
  // A copy anywhere else can often be read by others, and OpenSSH does not use such a file.
  await expect(field('키 파일의 위치')).toHaveAttribute('placeholder', /^C:\\Users\\.*\\\.ssh\\/);
  await field('키 파일의 위치').fill('"D:\\id"');
  await expect(button(page, '추가')).toBeEnabled();
  await button(page, '찾아보기…').click();
  await expect(field('키 파일의 위치')).toHaveValue('C:\\keys\\id_ed25519');
  await button(page, '추가').click();
  await expect(dialog(page)).toBeHidden();
  expect(await asked(page)).toEqual([['pick_key_file', { start: 'D:\\id', title: '키 파일 선택' }], ['save_server', { replace: false,
    server: { ...added, name: 'shop', port: 2222, startPath: '/var/www/한글', auth: { kind: 'key_file', path: 'C:\\keys\\id_ed25519' } } }]]);
});

test('a name that is taken can be changed without typing the rest again', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await remoteFault(page, 'save_server', 'destination_exists');
  await page.keyboard.press('Enter');
  await expect(dialog(page).getByRole('alert')).toHaveText('같은 이름의 서버가 이미 있습니다. 다른 이름을 쓰세요. 대소문자는 구분하지 않습니다.');
  await remoteFault(page, 'save_server');
  await dialog(page).getByLabel('표시 이름').fill('web-02');
  await expect(dialog(page).getByRole('alert')).toHaveCount(0);
  await page.keyboard.press('Enter');
  await expect(dialog(page)).toBeHidden();
  expect((await asked(page)).at(-1)).toEqual(['save_server', { server: { ...added, name: 'web-02' }, replace: false }]);
});

test('trying asks for the fingerprint first, then for the password', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await nextLogin(page, { asks: [{ kind: 'host_key', host: 'web-01.example.com', algorithm: 'ED25519', fingerprint: 'SHA256:EXAMPLEx1exampleX2exampleX3exampleX4example' }, { kind: 'password' }] });
  await button(page, '접속 시험').click();
  const unknown = page.getByRole('dialog', { name: '처음 접속하는 서버입니다', exact: true });
  await expect(unknown).toContainText('web-01.example.com의 서버 키가 이 PC에 등록되어 있지 않습니다.');
  await expect(unknown).toContainText('SHA256:EXAMPLEx1exampleX2exampleX3exampleX4example');
  // Enter by habit does not confirm it.
  await expect(unknown.getByRole('button', { name: '취소' })).toBeFocused();
  await button(page, '확인했음, 접속').click();
  await expect(login(page)).toContainText('deploy@web-01.example.com');
  await expect(login(page).getByLabel('비밀번호', { exact: true })).toBeFocused();
  await expect(login(page).getByRole('checkbox', { name: '이 PC에 비밀번호 저장' })).not.toBeChecked();
  await expect(login(page).getByRole('button', { name: '접속', exact: true })).toBeDisabled();
  await page.keyboard.type('s3cret-Pass');
  await page.keyboard.press('Enter');
  await expect(login(page)).toBeHidden();
  await expect(dialog(page).getByRole('status')).toHaveText('접속했습니다.');
  expect(await holds(page, 's3cret-Pass')).toBe(false);
  const answers = (await remoteCalls(page)).filter(([command]) => command === 'answer_login_prompt');
  expect(answers).toEqual([['answer_login_prompt', { id: 'question-1', answer: 'yes', save: false }], ['answer_login_prompt', { id: 'question-2', answer: 's3cret-Pass', save: false }]]);
  await button(page, '추가').click();
  await expect(dialog(page)).toBeHidden();
});

test('the box for storing a password starts off and remembers the last choice', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await nextLogin(page, { asks: [{ kind: 'password' }], notStored: true });
  const box = login(page).getByRole('checkbox', { name: '이 PC에 비밀번호 저장' });
  await button(page, '접속 시험').click();
  await box.check();
  // Closing the question is not a choice.
  await page.keyboard.press('Escape');
  await expect(login(page)).toBeHidden();
  await expect(dialog(page).getByRole('alert')).toHaveCount(0);
  await button(page, '접속 시험').click();
  await expect(box).not.toBeChecked();
  await box.check();
  await login(page).getByLabel('비밀번호', { exact: true }).fill('one');
  await login(page).getByRole('button', { name: '접속', exact: true }).click();
  await expect(dialog(page).getByRole('status')).toHaveText('접속했습니다. 입력한 내용을 저장하지 못해 다음에 다시 묻습니다.');
  await button(page, '접속 시험').click();
  await expect(box).toBeChecked();
  await page.keyboard.press('Escape');
  const answers = (await remoteCalls(page)).filter(([command]) => command === 'answer_login_prompt').map(([, args]) => [args?.answer, args?.save]);
  expect(answers).toEqual([[null, false], ['one', true], [null, false]]);
});

test('a stored password that does not work is named, and the new one is to be stored', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  const typed = (save: boolean) => ({ kind: 'password', refused: { stored: false, save } }) as const;
  await nextLogin(page, { asks: [{ kind: 'password', refused: { stored: true, save: true } }, typed(true), typed(false)] });
  await button(page, '접속 시험').click();
  const told = login(page).getByRole('alert');
  const box = login(page).getByRole('checkbox', { name: '이 PC에 비밀번호 저장' });
  const enter = async (password: string) => { await page.keyboard.type(password); await page.keyboard.press('Enter'); };
  await expect(told).toHaveText('저장한 비밀번호로는 로그인하지 못했습니다. 비밀번호를 입력하세요.');
  await expect(box).toBeChecked();
  await enter('one');
  await expect(told).toHaveText('서버가 비밀번호를 받아들이지 않았습니다. 다시 입력하세요.');
  await expect(box).toBeChecked();
  // Nobody has chosen that for other servers.
  expect(await page.evaluate(() => localStorage.getItem('projectpane.pref.saveLogins'))).toBeNull();
  await box.uncheck();
  await login(page).getByLabel('비밀번호', { exact: true }).focus();
  await enter('two');
  await expect(box).not.toBeChecked();
  await enter('three');
  await expect(dialog(page).getByRole('status')).toHaveText('접속했습니다.');
  const answers = (await remoteCalls(page)).filter(([command]) => command === 'answer_login_prompt').map(([, args]) => [args?.answer, args?.save]);
  expect(answers).toEqual([['one', true], ['two', false], ['three', false]]);
});

test('an answer that OpenSSH would cut off is not sent', async ({ page }) => {
  // It takes 1,023 bytes.
  const longest = '가'.repeat(341);
  await openDialog(page);
  await fill(page);
  await nextLogin(page, { asks: [{ kind: 'password', refused: { stored: false, save: false } }] });
  await button(page, '접속 시험').click();
  const field = login(page).getByLabel('비밀번호', { exact: true });
  await field.fill(`${longest}.`);
  await page.keyboard.press('Enter');
  await expect(login(page).getByRole('alert')).toHaveText('너무 길어서 보내지 않았습니다. 영문과 숫자로 1,023자까지 보낼 수 있습니다.');
  await expect(field).toHaveValue('');
  await expect(login(page).getByRole('button', { name: '접속', exact: true })).toBeDisabled();
  expect(await names(page)).toEqual(['try_server']);
  await field.fill(longest);
  await expect(login(page).getByRole('alert')).toHaveText('서버가 비밀번호를 받아들이지 않았습니다. 다시 입력하세요.');
  await page.keyboard.press('Enter');
  await expect(dialog(page).getByRole('status')).toHaveText('접속했습니다.');
  expect((await asked(page)).at(-1)).toEqual(['answer_login_prompt', { id: 'question-1', answer: longest, save: false }]);
});

test('a code cannot be stored, and shows what the server asks', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await page.evaluate(() => localStorage.setItem('projectpane.pref.saveLogins', 'true'));
  await nextLogin(page, { asks: [{ kind: 'other', text: '(deploy@web-01.example.com) Two-factor login\n\n 1. Push\n\nCode: ' }, { kind: 'other', refused: true }] });
  await button(page, '접속 시험').click();
  await expect(login(page)).toContainText('Two-factor login');
  await expect(login(page).getByRole('checkbox')).toHaveCount(0);
  await expect(login(page)).toContainText('입력한 내용은 저장하지 않습니다.');
  // ssh.exe asks here as well, so nothing is said about who does.
  await expect(login(page)).not.toContainText('서버가');
  await login(page).getByLabel('답').fill('123456');
  await page.keyboard.press('Enter');
  // The next question starts empty.
  await expect(login(page).getByRole('alert')).toHaveText('앞의 답으로는 접속하지 못했습니다. 다시 입력하세요.');
  await expect(login(page).getByLabel('답')).toHaveValue('');
  // Some servers go on after an empty answer.
  await page.keyboard.press('Enter');
  await expect(dialog(page).getByRole('status')).toHaveText('접속했습니다.');
  const answers = (await remoteCalls(page)).filter(([command]) => command === 'answer_login_prompt').map(([, args]) => [args?.answer, args?.save]);
  expect(answers).toEqual([['123456', false], ['', false]]);
});

test('the passphrase of a key says which file it is for', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  const file = 'C:\\keys\\id_ed25519';
  await nextLogin(page, { asks: [{ kind: 'passphrase', file, refused: { stored: true, save: true } }, { kind: 'passphrase', file, refused: { stored: false, save: false } }] });
  await button(page, '접속 시험').click();
  await expect(login(page)).toContainText('키 파일: C:\\keys\\id_ed25519');
  await expect(login(page).getByRole('alert')).toHaveText('저장한 암호로는 키 파일을 열지 못했습니다. 암호를 입력하세요.');
  await expect(login(page).getByRole('checkbox', { name: '이 PC에 암호 저장' })).toBeChecked();
  await expect(login(page).getByLabel('키 파일의 암호')).toBeFocused();
  await page.keyboard.type('one');
  await page.keyboard.press('Enter');
  await expect(login(page).getByRole('alert')).toHaveText('암호가 키 파일과 맞지 않습니다. 다시 입력하세요.');
});

test('a trial that is stopped says nothing later, and closing ends its connection', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  for (const late of [{}, { fault: 'auth_failed' }, { fault: 'cancelled' }]) {
    await nextLogin(page, { late: true });
    await button(page, '접속 시험').click();
    await expect(dialog(page).getByRole('status')).toHaveText('접속하는 중…');
    await expect(dialog(page).getByLabel('주소')).toBeDisabled();
    await button(page, '시험 멈추기').click();
    await expect(dialog(page).getByRole('status')).toHaveCount(0);
    await expect(dialog(page).getByLabel('주소')).toBeEnabled();
    await expect(button(page, '접속 시험')).toBeFocused();
    // Its answer was on the way already.
    await endLogin(page, late);
    await settle(page);
    await expect(dialog(page).getByRole('status')).toHaveCount(0);
    await expect(dialog(page).getByRole('alert')).toHaveCount(0);
  }
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toBeHidden();
  expect(await names(page)).toEqual([...Array<string[]>(3).fill(['try_server', 'end_server_trial']).flat(), 'end_server_trial']);
});

for (const [how, leave] of [
  ['stopped', (page: Page) => button(page, '시험 멈추기').click()],
  ['left with the dialog', (page: Page) => page.keyboard.press('Escape')],
] as const) {
  test(`a trial that is ${how} in its first moment never begins`, async ({ page }) => {
    await openDialog(page);
    await fill(page);
    // The first trial of all waits until questions can be noticed.
    await page.evaluate(() => {
      const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
      const ready = new Promise<void>(resolve => { Reflect.set(window, 'noticed', resolve); });
      bridge.invoke = async (command: string, args: unknown) => { if (command === 'login_prompts') await ready; return previous(command, args); };
    });
    await button(page, '접속 시험').click();
    await expect(dialog(page).getByRole('status')).toHaveText('접속하는 중…');
    await leave(page);
    await page.evaluate(() => { Reflect.get(window, 'noticed')(); });
    await settle(page);
    expect(await names(page)).toEqual(['end_server_trial']);
  });
}

test('pressing or clicking once more does not stop a trial', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await nextLogin(page, { late: true });
  await button(page, '접속 시험').dblclick();
  await expect(dialog(page).getByRole('status')).toHaveText('접속하는 중…');
  await page.keyboard.press('Enter');
  await settle(page);
  expect(await names(page)).toEqual(['try_server']);
  // The dialog of a question gives the focus back to a button that does nothing now.
  await button(page, '시험 멈추기').click();
  await nextLogin(page, { asks: [{ kind: 'password' }], late: true });
  await page.keyboard.press('Enter');
  await login(page).getByLabel('비밀번호', { exact: true }).fill('one');
  await page.keyboard.press('Enter');
  await expect(login(page)).toBeHidden();
  await page.keyboard.press('Enter');
  await settle(page);
  await expect(dialog(page).getByRole('status')).toHaveText('접속하는 중…');
  await endLogin(page);
  await expect(dialog(page).getByRole('status')).toHaveText('접속했습니다.');
  await expect(button(page, '접속 시험')).toBeFocused();
  expect(await names(page)).toEqual(['try_server', 'end_server_trial', 'try_server', 'answer_login_prompt']);
});

test('a key that is held down answers one question only', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  const hold = async (key: string) => { for (let n = 0; n < 3; n++) { await page.keyboard.down(key); await settle(page); } };
  await nextLogin(page, { asks: [{ kind: 'password' }, { kind: 'other' }, { kind: 'host_key', host: 'web-01.example.com', algorithm: 'ED25519', fingerprint: 'SHA256:EXAMPLE' }] });
  await button(page, '접속 시험').click();
  await login(page).getByLabel('비밀번호', { exact: true }).fill('one');
  await hold('Enter');
  // An empty answer could be sent here.
  await expect(login(page).getByLabel('답')).toBeFocused();
  await page.keyboard.up('Enter');
  await hold('Enter');
  const unknown = page.getByRole('dialog', { name: '처음 접속하는 서버입니다', exact: true });
  await expect(unknown.getByRole('button', { name: '취소' })).toBeFocused();
  await page.keyboard.up('Enter');
  await hold('Escape');
  await expect(unknown).toBeHidden();
  await expect(dialog(page)).toBeVisible();
  await page.keyboard.up('Escape');
  const answers = (await remoteCalls(page)).filter(([command]) => command === 'answer_login_prompt').map(([, args]) => args?.answer);
  expect(answers).toEqual(['one', '', null]);
  // And in the dialog itself.
  await nextLogin(page, { late: true });
  await expect(button(page, '접속 시험')).toBeFocused();
  await hold('Enter');
  await expect(dialog(page).getByRole('status')).toHaveText('접속하는 중…');
  await page.keyboard.up('Enter');
  await button(page, '시험 멈추기').focus();
  await hold('Enter');
  await expect(dialog(page).getByRole('status')).toHaveCount(0);
  expect((await names(page)).slice(-2)).toEqual(['try_server', 'end_server_trial']);
});

test('a question that nobody has answered is told', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await nextLogin(page, { fault: 'login_needed' });
  await button(page, '접속 시험').click();
  await expect(dialog(page).getByRole('alert')).toHaveText('답이 없어 접속을 멈췄습니다. 다시 시험하세요.');
});

test('without ssh.exe the way to add it is shown', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await nextLogin(page, { fault: 'ssh_missing' });
  await button(page, '접속 시험').click();
  await expect(dialog(page).getByRole('alert')).toContainText('OpenSSH 클라이언트');
  await button(page, '‘선택적 기능’ 설정 열기').click();
  expect((await asked(page)).at(-1)).toEqual(['open_optional_features', {}]);
  await remoteFault(page, 'open_optional_features', 'launch_failed');
  await button(page, '‘선택적 기능’ 설정 열기').click();
  await expect(dialog(page).getByRole('alert').last()).toContainText('Windows 설정을 열지 못했습니다.');
});

test('an OpenSSH that is too old says which version it is', async ({ page }) => {
  await openDialog(page);
  await fill(page);
  await nextLogin(page, { fault: 'ssh_outdated' });
  await button(page, '접속 시험').click();
  const told = '이 PC의 OpenSSH가 오래되어 쓸 수 없습니다. 8.6 이상이 필요합니다. Windows를 업데이트하거나 새 OpenSSH를 설치한 뒤 다시 연결하세요.';
  await expect(dialog(page).getByRole('alert')).toHaveText(`${told} 지금 버전은 7.7p1입니다.`);
  // Windows has the feature already.
  await expect(button(page, '‘선택적 기능’ 설정 열기')).toHaveCount(0);
  await remoteFault(page, 'outdated_ssh_version', 'io_error');
  await button(page, '접속 시험').click();
  await expect(dialog(page).getByRole('alert')).toHaveText(told);
});

/** The dialog of a server that is in the list already. */
async function openDetails(page: Page, row: { readonly saved: Omit<typeof added, 'auth'> & { readonly auth: { readonly kind: string; readonly path?: string } } | null; readonly savedLogin: boolean }) {
  await installProjects(page);
  await installRemote(page);
  await page.addInitScript(row => Reflect.set(window, 'serverRow', row), { name: 'web-01', state: 'idle', fault: null, ...row });
  await page.goto('/');
  await page.addScriptTag({ type: 'module', url: '/tests/browser/server-dialog-fixture.tsx' });
  const details = page.getByRole('dialog', { name: '서버 정보', exact: true });
  await expect(details).toBeVisible();
  return details;
}

test('a server that was added can be changed, but not its name', async ({ page }) => {
  const details = await openDetails(page, { saved: { ...added, port: 2222, startPath: '/srv' }, savedLogin: false });
  await expect(details.getByLabel('주소')).toHaveValue('web-01.example.com');
  await expect(details.getByLabel('포트')).toHaveValue('2222');
  await expect(details.getByLabel('처음 열 폴더')).toHaveValue('/srv');
  await expect(details.getByLabel('표시 이름')).toHaveCount(0);
  await expect(button(page, '저장한 비밀번호 지우기')).toHaveCount(0);
  await details.getByLabel('주소').fill('new.example.com');
  await remoteFault(page, 'save_server', 'busy');
  await page.keyboard.press('Enter');
  await expect(details.getByRole('alert')).toBeVisible();
  await remoteFault(page, 'save_server');
  await button(page, '저장').click();
  await expect(details).toBeHidden();
  const changed = { ...added, host: 'new.example.com', port: 2222, startPath: '/srv' };
  expect((await asked(page)).at(-1)).toEqual(['save_server', { server: changed, replace: true }]);
});

test('a stored password is removed in the details of its server', async ({ page }) => {
  const details = await openDetails(page, { saved: { ...added, auth: { kind: 'password' } }, savedLogin: true });
  await remoteFault(page, 'forget_server_login', 'io_error');
  await button(page, '저장한 비밀번호 지우기').click();
  await expect(details.getByRole('alert')).toBeVisible();
  await remoteFault(page, 'forget_server_login');
  await button(page, '저장한 비밀번호 지우기').click();
  await expect(details.getByRole('status')).toHaveText('저장한 비밀번호를 지웠습니다. 다음에 접속할 때 묻습니다.');
  await expect(button(page, '저장한 비밀번호 지우기')).toHaveCount(0);
  const forget = ['forget_server_login', { name: 'web-01' }];
  expect(await remoteCalls(page)).toEqual([forget, forget]);
});

test('what opens a key file is not called the password of the server', async ({ page }) => {
  const details = await openDetails(page, { saved: { ...added, auth: { kind: 'key_file', path: 'C:\\keys\\id_ed25519' } }, savedLogin: true });
  await expect(details).toContainText('이 서버에 로그인할 때 쓰는 암호가 Windows에 저장되어 있습니다.');
  await button(page, '저장한 암호 지우기').click();
  await expect(details.getByRole('status')).toHaveText('저장한 암호를 지웠습니다. 이 암호를 쓰던 서버는 다음에 접속할 때 묻습니다.');
});

test('a server of the ssh config says where it is changed', async ({ page }) => {
  const details = await openDetails(page, { saved: null, savedLogin: true });
  await expect(details).toHaveAccessibleDescription(/~\/\.ssh\/config에 있는 서버입니다/);
  await expect(details.getByRole('textbox')).toHaveCount(0);
  await expect(button(page, '저장')).toHaveCount(0);
  // Enter by habit removes nothing.
  await expect(details.getByRole('button', { name: '닫기' })).toBeFocused();
  await expect(button(page, '저장한 암호 지우기')).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(details).toBeHidden();
  expect(await remoteCalls(page)).toEqual([]);
});

test('servers stay hidden without the setting, and nothing asks for them', async ({ page }) => {
  await installProjects(page);
  await installRemote(page, { servers: false });
  await page.goto('/');
  await page.getByRole('button', { name: /프로젝트, 폴더, 명령 찾기/ }).click();
  await page.keyboard.type('서버');
  await expect(page.getByRole('option', { name: /서버 추가/ })).toHaveCount(0);
  const calls = await page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args?: { event?: string } }[]).filter(({ command, args }) => /server|login_prompt/.test(command) || args?.event === 'projectpane-remote'));
  expect(calls).toEqual([]);
  expect(await remoteCalls(page)).toEqual([]);
});

test('with the setting on, nothing about servers runs before something shows them', async ({ page }) => {
  await installProjects(page);
  await installRemote(page);
  await page.goto('/');
  const listening = () => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { args?: { event?: string } }[]).filter(({ args }) => args?.event === 'projectpane-remote').length);
  const calls = () => page.evaluate(() => Reflect.get(window, 'remote').calls);
  // The tab on the screen shows a folder of this PC that is gone.
  await expect(page.getByRole('region', { name: '패널 1' }).getByRole('alert')).toBeVisible();
  await settle(page);
  // What an earlier run could not upload is asked for once.
  const left = ['list_edits', {}];
  expect([await calls(), await listening()]).toEqual([[left], 0]);
  // The palette shows the favorites on servers.
  await addServer(page);
  expect([await calls(), await listening()]).toEqual([[left, ['list_servers', {}]], 1]);
  await fill(page);
  await button(page, '접속 시험').click();
  await expect(dialog(page).getByRole('status')).toHaveText('접속했습니다.');
  // Now the questions of a login are waited for too.
  expect(await listening()).toBe(2);
});
