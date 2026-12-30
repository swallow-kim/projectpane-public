import { expect, it, vi } from 'vitest';
import { followCreatedEntries } from './created-entries';

it('hands over what was made once, when its operation is done', () => {
  const made = vi.fn(), follow = followCreatedEntries<string>(made);
  follow.expect('job', 'copies'); follow.ended([{ id: 'other', succeeded: true }]);
  expect(made).not.toHaveBeenCalled();
  follow.ended([{ id: 'job', succeeded: true }]); follow.ended([{ id: 'job', succeeded: true }]);
  expect(made.mock.calls).toEqual([['copies']]);
});
it('knows an operation that was done before its start was answered', () => {
  const made = vi.fn(), follow = followCreatedEntries<string>(made);
  follow.ended([{ id: 'quick', succeeded: true }, { id: 'failed', succeeded: false }]);
  follow.expect('quick', 'copies'); follow.expect('failed', 'nothing');
  expect(made.mock.calls).toEqual([['copies']]);
});
it('keeps what was made while it is held, and hands over the latest once', () => {
  let held = true;
  const made = vi.fn(), follow = followCreatedEntries<string>(made, () => held);
  follow.expect('job', 'copies'); follow.ended([{ id: 'job', succeeded: true }]);
  follow.release(); expect(made).not.toHaveBeenCalled();
  held = false; follow.release(); follow.release();
  expect(made.mock.calls).toEqual([['copies']]);
  held = true; follow.expect('next', 'a'); follow.ended([{ id: 'next', succeeded: true }]);
  follow.expect('later', 'b'); held = false; follow.release();
  follow.ended([{ id: 'later', succeeded: true }]);
  held = true; follow.expect('last', 'c'); follow.ended([{ id: 'last', succeeded: true }]); follow.forget(); held = false; follow.release();
  expect(made.mock.calls).toEqual([['copies'], ['b']]);
});
it('forgets an operation that failed or that a later one replaced', () => {
  const made = vi.fn(), follow = followCreatedEntries<string>(made);
  follow.expect('first', 'a'); follow.expect('second', 'b'); follow.ended([{ id: 'first', succeeded: true }]);
  follow.ended([{ id: 'second', succeeded: false }]); follow.ended([{ id: 'second', succeeded: true }]);
  expect(made).not.toHaveBeenCalled();
});
