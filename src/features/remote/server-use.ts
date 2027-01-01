import { setServerTabs } from '../../shared/remote-ipc';
import { parseRemotePath } from '../../shared/remote-path';
import { loadRemoteTabs, type RemoteTabs } from './remote-tabs';

const NONE = JSON.stringify([[], []]);
const serversOf = (paths: readonly string[]) => paths.flatMap(path => parseRemotePath(path)?.server ?? []);

/**
 * Tells the core which servers are in tabs, so that it ends the connections
 * nobody needs any more. Nobody without servers pays for it: nothing is told
 * before the first one is in a tab.
 */
export class ServerUse {
  /** The projects that were on the screen in this run. */
  private readonly opened = new Set<string>();
  private told = NONE;
  private now = NONE;
  private telling = false;

  constructor(private readonly tell: (active: readonly string[], parked: readonly string[]) => Promise<void> = setServerTabs,
    private readonly tabsOf: (projectId: string) => RemoteTabs = loadRemoteTabs) {}

  /**
   * `paths` are the folders of all tabs on the screen, also of panes that the
   * layout hides, and `rootOf` tells the folder on a server that is the root of a
   * project. No `projectId` for a workspace that is no project.
   */
  show(projectId: string | null, paths: readonly string[], rootOf: (projectId: string) => string | undefined = () => undefined): void {
    if (projectId !== null) this.opened.add(projectId);
    const active = [...paths, projectId === null ? '' : rootOf(projectId) ?? ''];
    const parked = [...this.opened].filter(id => id !== projectId).flatMap(id => [...Object.values(this.tabsOf(id)), rootOf(id) ?? '']);
    this.now = JSON.stringify([active, parked].map(paths => [...new Set(serversOf(paths))].sort()));
    if (!this.telling) void this.send();
  }

  /** One at a time, as two on their way could arrive in the other order. */
  private async send(): Promise<void> {
    this.telling = true;
    try {
      while (this.now !== this.told) {
        const next = this.now;
        const [active, parked] = JSON.parse(next) as [string[], string[]];
        await this.tell(active, parked);
        this.told = next;
      }
    } catch { /* The next change tells it again. */ } finally { this.telling = false; }
  }
}
