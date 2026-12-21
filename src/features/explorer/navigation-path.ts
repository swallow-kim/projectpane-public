import { normalizeAbsolutePath } from '../../shared/projects-path';

/** Address-bar relative paths belong to the project, never to a pane's current folder. */
export function resolveNavigationPath(input: string, projectRoot?: string, fullOnly = false): string {
  if (/^[A-Za-z]:[\\/]/.test(input) || /^[\\/]{2}/.test(input)) return input;
  // A project rooted at This PC has no folder to resolve against, and its saved tabs hold full paths only.
  if (!projectRoot) { if (fullOnly) throw new Error('invalid_path'); return input; }
  // Drive-relative and volume-root-relative input is ambiguous; require an absolute path instead.
  if (/^[\\/]/.test(input) || input.includes(':')) throw new Error('invalid_path');
  return normalizeAbsolutePath(projectRoot.replace(/[\\/]+$/, '') + '\\' + input);
}
