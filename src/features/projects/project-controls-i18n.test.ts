import { afterEach, expect, it } from 'vitest';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { setLanguage } from '../../shared/i18n';
import { ProjectTabs } from './ProjectTabs';
import { projectActionAllowed, projectActionText, projectColorText, projectPresetMissing, type ProjectToolbarProps } from './project-actions';
import { UpdateControl } from '../updates/UpdateControl';

afterEach(() => { setLanguage('ko'); });
const noop = () => {};
const props: ProjectToolbarProps = {
  projects: [{ id: 'p', name: '업데이트', rootPath: 'C:\작업', hasPreset: false, color: 'teal' }],
  selectedId: 'p', onSelect: noop, onCreate: noop, onEdit: noop, onDuplicate: noop,
  onRemoveFromList: noop, onSaveCurrentAsPreset: noop, onRestorePreset: noop, onDeletePreset: noop, onRetry: noop,
};
it('renders project controls in either language without translating a user project name', () => {
  setLanguage('en');
  const english = renderToStaticMarkup(createElement(ProjectTabs, { ...props, onAction: noop }));
  expect(english).toContain('aria-label="Projects"');
  expect(english).toContain('aria-label="New project"');
  expect(english).toContain('data-project-color="teal"');
  expect(english).toContain('업데이트');
  const actions = projectActionText();
  expect(actions.edit.label).toBe('Edit project');
  expect(actions.restorePreset.label).toBe('Restore preset');
  expect(actions.deletePreset.label).toBe('Delete preset');
  expect(projectColorText(null)).toBe('Windows accent');
  setLanguage('ko');
  const korean = renderToStaticMarkup(createElement(ProjectTabs, { ...props, onAction: noop }));
  expect(korean).toContain('aria-label="프로젝트"');
  expect(korean).toContain('aria-label="새 프로젝트"');
  expect(projectColorText(null)).toBe('Windows 강조색');
});
it('disables restoring and deleting a preset the project does not have, and says why', () => {
  // The project has no saved preset: restoring and deleting are disabled for that reason alone.
  for (const action of ['restorePreset', 'deletePreset'] as const) {
    expect(projectActionAllowed(props, action)).toBe(false);
    expect(projectPresetMissing(props, action)).toBe(true);
  }
  expect(projectActionAllowed(props, 'savePreset')).toBe(true);
  expect(projectPresetMissing(props, 'savePreset')).toBe(false);
  const saved = { ...props, projects: [{ ...props.projects[0]!, hasPreset: true }] };
  expect(projectActionAllowed(saved, 'restorePreset')).toBe(true);
  expect(projectPresetMissing(saved, 'deletePreset')).toBe(false);
  expect(projectActionAllowed({ ...saved, readOnly: true }, 'restorePreset')).toBe(false);
});
it('renders update safety instructions and controls in English', () => {
  setLanguage('en');
  const html = renderToStaticMarkup(createElement(UpdateControl, { ready: false, persisted: false, readOnly: false, onPreparing: noop, open: true, close: noop }));
  expect(html).toContain('ProjectPane updates');
  expect(html).toContain('Installation not confirmed');
  expect(html).toContain('In-app installation is unavailable for ZIP');
  expect(html).toContain('Downloads and installs only when you choose to.');
  expect(html).not.toMatch(/[가-힣]/);
});
