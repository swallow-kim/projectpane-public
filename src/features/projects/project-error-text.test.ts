import { afterEach, expect, it } from 'vitest';
import { setLanguage } from '../../shared/i18n';
import { projectErrorText } from './project-error-text';

afterEach(() => { setLanguage('ko'); });
it('translates a stored project error at render time and preserves unknown text', () => {
  const stored = '세션을 저장하지 못했습니다. 다시 시도하세요.';
  setLanguage('en');
  expect(projectErrorText(stored)).toBe('Could not save the session. Try again.');
  expect(projectErrorText('저장된 프리셋이 없습니다.')).toBe('No preset is saved.');
  expect(projectErrorText('프로젝트의 루트를 저장하지 못했습니다. 앱을 다시 시작하면 이 프로젝트가 다른 폴더에서 열릴 수 있습니다. 다시 시도하세요.')).toBe('Could not save the root of the project. After a restart of the app the project may open at another folder. Try again.');
  expect(projectErrorText('unchanged details')).toBe('unchanged details');
  expect(projectErrorText(null)).toBeNull();
  setLanguage('ko');
  expect(projectErrorText(stored)).toBe(stored);
});
