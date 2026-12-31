import { normalizeAbsolutePath } from '../../shared/projects-path';
import { isRemotePath, parseRemotePath, showRemotePath, typedRemotePath } from '../../shared/remote-path';

/**
 * Address-bar relative paths belong to the project, never to a pane's current
 * folder. Only a path from the top, such as `/etc`, belongs to the server whose
 * folder `shown` is. An address on a server is taken as somebody types it;
 * for a folder that is known `read` is `parseRemotePath`.
 */
export function resolveNavigationPath(input: string, projectRoot?: string, fullOnly = false, shown = '', read = typedRemotePath): string {
  const server = parseRemotePath(shown)?.server;
  const place = server && /^\/(?!\/)/.test(input) ? showRemotePath({ server, path: input }) : input;
  if (isRemotePath(place)) {
    const parsed = read(place);
    if (!parsed) throw new Error('invalid_path');
    return showRemotePath(parsed);
  }
  if (/^[A-Za-z]:[\\/]/.test(input) || /^[\\/]{2}/.test(input)) return input;
  // A project rooted at This PC has no folder to resolve against, and its saved tabs hold full paths only.
  if (!projectRoot) { if (fullOnly) throw new Error('invalid_path'); return input; }
  // Drive-relative and volume-root-relative input is ambiguous; require an absolute path instead.
  if (/^[\\/]/.test(input) || input.includes(':')) throw new Error('invalid_path');
  return normalizeAbsolutePath(projectRoot.replace(/[\\/]+$/, '') + '\\' + input);
}
