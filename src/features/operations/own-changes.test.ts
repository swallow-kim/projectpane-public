import { expect, it } from 'vitest';
import { createOwnChanges, folderKey, parentFolder, OWN_CHANGE_GRACE_MS, OWN_CHANGE_MISSING_MS, OWN_CHANGE_UNCONFIRMED_MS } from './own-changes';

function clock() {
  let now = 1000;
  return { now: () => now, advance: (ms: number) => { now += ms; } };
}

it('a running job covers its folders, in any spelling, until it is seen finished and the grace time passes', async () => {
  const time = clock();
  const own = createOwnChanges(time.now);
  await own.run('job', ['C:\\Work\\Target'], async () => ({ id: 'job-1' }), job => job.id);
  expect(own.covers('c:\\work\\target\\')).toBe(true);
  expect(own.covers('C:\\Work')).toBe(false);
  expect(own.covers('C:\\Work\\Target\\Sub')).toBe(false);
  // A long job stays covered while the job list shows it running.
  time.advance(60_000);
  own.settle('job', [{ id: 'job-1', active: true }]);
  expect(own.covers('C:\\Work\\Target')).toBe(true);
  // An operation list knows nothing of copy jobs.
  own.settle('operation', []);
  expect(own.covers('C:\\Work\\Target')).toBe(true);
  own.settle('job', [{ id: 'job-1', active: false }]);
  time.advance(OWN_CHANGE_GRACE_MS - 1);
  expect(own.covers('C:\\Work\\Target')).toBe(true);
  time.advance(1);
  expect(own.covers('C:\\Work\\Target')).toBe(false);
});

it('a job missing from a list read well after it started has ended; one just started has not', async () => {
  const time = clock();
  const own = createOwnChanges(time.now);
  await own.run('job', ['D:\\a'], async () => 'job-2', id => id);
  own.settle('job', []);
  expect(own.covers('D:\\a')).toBe(true);
  time.advance(OWN_CHANGE_MISSING_MS);
  own.settle('job', []);
  time.advance(OWN_CHANGE_GRACE_MS);
  expect(own.covers('D:\\a')).toBe(false);
});

it('a start that fails still covers its folders for the grace time, then not', async () => {
  const time = clock();
  const own = createOwnChanges(time.now);
  await expect(own.run('operation', ['D:\\a', null], async () => { throw new Error('lost reply'); }, () => 'x')).rejects.toThrow('lost reply');
  expect(own.covers('D:\\a')).toBe(true);
  time.advance(OWN_CHANGE_GRACE_MS);
  expect(own.covers('D:\\a')).toBe(false);
});

it('a start whose answer never comes stops covering after a while', () => {
  const time = clock();
  const own = createOwnChanges(time.now);
  void own.run('job', ['D:\\a'], () => new Promise<string>(() => {}), id => id);
  expect(own.covers('D:\\a')).toBe(true);
  time.advance(OWN_CHANGE_UNCONFIRMED_MS);
  expect(own.covers('D:\\a')).toBe(false);
});

it('folder keys and parents', () => {
  expect(folderKey('C:\\')).toBe('c:\\');
  expect(folderKey('C:/A/B/')).toBe('c:\\a\\b');
  expect(parentFolder('C:\\A\\b.txt')).toBe('C:\\A');
  expect(parentFolder('C:\\b.txt')).toBe('C:\\');
  expect(parentFolder('C:\\')).toBe(null);
});
