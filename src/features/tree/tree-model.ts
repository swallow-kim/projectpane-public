import { childPath, folderName, isPlainName } from '../explorer/navigation';
import { isConnectionFault, toFaultCode, type FaultCode } from '../../shared/fault';
import { namesBelow, samePath, volumeRoot } from '../../shared/folder-path';
import { isRemotePath, parseRemotePath } from '../../shared/remote-path';
import type { TreeFolders, TreeIdentity, TreeTransport } from '../../shared/tree-contracts';

/** Projects whose open folders one tree remembers, so switching back shows them again. */
const MAX_FORESTS = 4;
/** Above this many folders in memory, the ones inside closed folders are forgotten; opening such a folder reads it again anyway. */
export const MAX_TREE_NODES = 50_000;
/** How long a running read may hold up what the person has asked for since before it has to wait its turn again. */
export const PREEMPT_MS = 300;
/** At most one read repeated by itself in this time for a folder that keeps failing, so it does not hold up the others. */
export const RETRY_PAUSE_MS = 60_000;
/** The folder did not answer, so it may answer later. */
const isUnanswered = (code: FaultCode): boolean => code === 'io_error' || code === 'busy' || isConnectionFault(code);
/** The server was stuck at this folder, and so was what the panes asked over the same connection. */
const isStuck = ({ error, path }: TreeNode): boolean => error === 'timeout' && isRemotePath(path);

export type TreeNode = {
  /** Its own for each node: one folder can be shown below two roots. */
  readonly key: number;
  readonly name: string;
  readonly path: string;
  readonly parent: TreeNode | null;
  readonly depth: number;
  expanded: boolean;
  /** The folders inside as last read; null before the first read. */
  children: readonly TreeNode[] | null;
  /** The last read stopped at a limit. */
  capped: boolean;
  error: FaultCode | null;
  /** Not before this time is a failed read repeated by itself. */
  retryAt: number;
};
export type TreeRow = { readonly node: TreeNode; readonly position: number; readonly siblings: number };
/** `wish` numbers what the person has done: the folder is needed for that, or nobody waits for it (0). */
type Read = { readonly node: TreeNode; wish: number };
/** A walk from a root down to the followed folder, opening the folders on the way. One that is `stuck` at a folder that cannot be read goes on when it can be. */
type Walk = { node: TreeNode; readonly names: readonly string[]; readonly wish: number; next: number; reread: boolean; stuck: boolean };
type Forest = { readonly root: TreeNode; outside: TreeNode | null; cursor: TreeNode;
  /** The folders that are to be read, each once. They go on waiting here while another root is shown. */
  queue: Read[] };

let lastKey = 0;
function folder(name: string, path: string, parent: TreeNode | null): TreeNode {
  return { key: ++lastKey, name, path, parent, depth: parent ? parent.depth + 1 : 0, expanded: false, children: null, capped: false, error: null, retryAt: 0 };
}
/** True for a folder known to hold no folders: it has no expander. */
export function isLeaf(node: TreeNode): boolean { return node.children?.length === 0 && !node.capped; }

function isWithin(node: TreeNode, ancestor: TreeNode): boolean {
  for (let at: TreeNode | null = node; at; at = at.parent) if (at === ancestor) return true;
  return false;
}
function childNamed(parent: TreeNode, name: string): TreeNode | undefined {
  const exact = parent.children?.find(child => child.name === name);
  if (exact) return exact;
  // Folded as `toPathRef` compares paths, so names in a WSL distribution keep their case.
  return parent.children?.find(child => child.name.toLowerCase() === name.toLowerCase() && samePath(child.path, childPath(parent.path, name)));
}

let lastGeneration = 0;
/** Higher than every one before it, also than those of an earlier run of the page. */
function nextGeneration(): number { return lastGeneration = Math.max(lastGeneration + 1, Date.now()); }

/**
 * The state of one folder tree: its roots, open folders, keyboard row and reads.
 * Each tree on screen has its own, named by its tree id; nothing here knows of
 * panes. A folder is read when it is opened, on `refresh`, and when `listed`
 * says the followed place listed it again. Nothing is read ahead or watched.
 */
export class FolderTreeModel {
  private forests = new Map<string, Forest>();
  private forest: Forest | null = null;
  private target: string | null = null;
  private walk: Walk | null = null;
  private wishes = 0;
  private running: { readonly read: Read; readonly identity: TreeIdentity; readonly since: number } | null = null;
  private preempt: ReturnType<typeof setTimeout> | undefined;
  private visible: readonly TreeRow[] | null = null;
  private disposed = false;
  private listeners = new Set<() => void>();
  private opened = false;
  // The latest listing of each followed folder the tree has heard of.
  private listings = new Map<string, string>();
  /** Changes with every change of what is drawn. */
  version = 0;
  /** Changes when the keyboard row should be scrolled into view. */
  reveal = 0;

  constructor(readonly treeId: string, private readonly api: TreeTransport) {}

  subscribe = (listener: () => void): (() => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = (): number => this.version;
  private changed() { this.version++; this.visible = null; for (const listener of [...this.listeners]) listener(); }

  get cursor(): TreeNode | null { return this.forest?.cursor ?? null; }
  private get queue(): Read[] { return this.forest?.queue ?? []; }
  get busy(): boolean { return this.running !== null || this.queue.length > 0; }
  isReading(node: TreeNode): boolean { return this.running?.read.node === node || this.queue.some(read => read.node === node); }

  /** The folders drawn now, top to bottom. */
  rows(): readonly TreeRow[] {
    if (this.visible) return this.visible;
    const rows: TreeRow[] = [];
    // A stack, not recursion: a path can be thousands of folders deep.
    const stack: { nodes: readonly TreeNode[]; at: number }[] = [{ nodes: this.roots(), at: 0 }];
    while (stack.length) {
      const level = stack[stack.length - 1]!, node = level.nodes[level.at++];
      if (!node) { stack.pop(); continue; }
      rows.push({ node, position: level.at, siblings: level.nodes.length });
      if (node.expanded && node.children?.length) stack.push({ nodes: node.children, at: 0 });
    }
    return this.visible = rows;
  }
  private roots(): readonly TreeNode[] {
    if (!this.forest) return [];
    return this.forest.outside ? [this.forest.root, this.forest.outside] : [this.forest.root];
  }

  /** Shows the tree of the folder `path`, with the folders left open when it was last shown, or none. What was not read by then is read when it is shown again. */
  setRoot(path: string | null) {
    if (this.disposed || (this.forest?.root.path ?? null) === path) return;
    const unread = this.giveUp();
    if (unread) this.putBack(unread);
    this.walk = null; this.target = null; this.forest = null;
    if (path !== null) {
      const known = this.forests.get(path);
      const root = known?.root ?? folder(folderName(path), path, null);
      this.forest = known ?? { root, outside: null, cursor: root, queue: [] };
      this.forests.delete(path); this.forests.set(path, this.forest);
      if (this.forests.size > MAX_FORESTS) this.forests.delete(this.forests.keys().next().value!);
      if (known) this.pump(); else this.open(root);
    }
    this.changed();
  }

  /** The server called `name` is another one from now on, or there is none any more: nothing counts that was read there. */
  forgetServer(name: string) {
    if (this.disposed) return;
    const isThere = (path: string) => parseRemotePath(path)?.server === name;
    for (const path of this.listings.keys()) if (isThere(path)) this.listings.delete(path);
    const { forest, target } = this, isShown = forest !== null && [forest.root, forest.outside].some(top => top !== null && isThere(top.path));
    for (const [path, known] of this.forests) {
      if (isThere(path)) this.forests.delete(path);
      else if (known.outside && isThere(known.outside.path)) this.dropOutside(known);
    }
    if (!isShown) return;
    if (isThere(forest.root.path)) { this.giveUp(); this.forest = null; this.setRoot(forest.root.path); }
    this.target = null; this.follow(target);
    this.changed();
  }

  /**
   * Makes `path` the followed folder: the folders above it open and it becomes
   * the keyboard row. A folder outside the root is shown below its drive or
   * share, which goes away again when the followed folder is back inside.
   */
  follow(path: string | null) {
    const forest = this.forest;
    if (this.disposed || !forest || path === this.target) return;
    this.target = path; this.walk = null;
    if (!path) { this.changed(); return; }
    // A folder chosen in this tree stays where it was chosen, also when it is below both roots.
    if (samePath(forest.cursor.path, path)) { this.found(forest.cursor); return; }
    let root = forest.root, names = namesBelow(root.path, path);
    if (names) this.dropOutside();
    else {
      const volume = volumeRoot(path);
      names = volume === null ? null : namesBelow(volume, path);
      if (volume === null || !names) { this.dropOutside(); this.changed(); return; }
      if (!forest.outside || !samePath(forest.outside.path, volume)) { this.dropOutside(); forest.outside = folder(isRemotePath(volume) ? folderName(volume) : volume, volume, null); }
      root = forest.outside;
    }
    this.walk = { node: root, names, wish: ++this.wishes, next: 0, reread: false, stuck: false };
    this.step();
    this.changed();
  }
  isTarget(node: TreeNode): boolean { return this.target !== null && samePath(node.path, this.target); }

  private dropOutside(forest = this.forest) {
    const outside = forest?.outside;
    if (!forest || !outside) return;
    forest.outside = null;
    this.forget(node => isWithin(node, outside), forest);
    if (isWithin(forest.cursor, outside)) forest.cursor = forest.root;
  }
  private found(node: TreeNode) {
    this.walk = null;
    this.reach(node);
  }
  private reach(node: TreeNode) {
    if (this.forest) this.forest.cursor = node;
    this.reveal++;
    this.changed();
  }
  // Goes down as far as the folders already read allow, and asks for the next one.
  private step() {
    const walk = this.walk;
    if (walk) walk.stuck = false;
    while (walk && this.walk === walk) {
      const name = walk.names[walk.next];
      if (name === undefined) { this.found(walk.node); return; }
      const child = childNamed(walk.node, name);
      if (child) {
        walk.node.expanded = true;
        walk.node = child; walk.next++; walk.reread = false;
      } else if (walk.node.children === null || !walk.reread) {
        // Not there as last read: it may be new, so the folder is read once more. An answer that is under way can be too old for it, too.
        walk.reread = this.running?.read.node !== walk.node; walk.node.expanded = true;
        this.request(walk.node, walk.wish);
        return;
      } else { this.found(walk.node); return; } // Not listed (hidden by a limit, or gone): stop at the nearest folder.
    }
  }

  /**
   * A folder on a server can be one that may only be entered, as the one with
   * the homes of all people often is. The next folder on the way is there all
   * the same when the followed one could be listed.
   */
  private passThrough(node: TreeNode) {
    const walk = this.walk, name = walk?.names[walk.next];
    if (walk?.node !== node || name === undefined || node.error !== 'access_denied' || !isRemotePath(node.path)) return;
    if (this.target === null || !this.listings.has(this.target)) return;
    node.children = [...node.children ?? [], folder(name, childPath(node.path, name), node)];
    this.step();
  }

  /**
   * The followed place shows the reading `listing` of the folder `path`. A new
   * one means the folder may have changed, so the tree reads it too if it shows
   * what is inside; the same one again (another sort, another pane) does not.
   * Its drive answers now, so folders there that could not be read are tried again.
   */
  listed(path: string, listing: string) {
    if (this.disposed || !this.forest || this.listings.get(path) === listing) return;
    if (this.listings.size >= 256) this.listings.clear();
    this.listings.set(path, listing);
    if (this.walk?.stuck) { this.passThrough(this.walk.node); this.changed(); }
    const failed = this.retry(path);
    for (const root of this.roots()) {
      const names = namesBelow(root.path, path);
      if (!names) continue;
      let node: TreeNode | undefined = root, shown = true;
      for (const name of names) {
        if (!node) break;
        shown &&= node.expanded;
        node = childNamed(node, name);
      }
      if (!node || node.children === null || failed.includes(node)) continue;
      if (shown && (node.expanded || isLeaf(node))) { this.request(node); this.changed(); }
      // Out of sight: only a folder that looked empty has to be asked again when it is opened.
      else if (isLeaf(node)) { node.children = null; this.changed(); }
    }
  }

  /** The server that holds `path` can be reached again: folders there that could not be read are tried now. The person may have connected it for the folder `asked`. */
  reachable(path: string, asked?: TreeNode) {
    if (this.disposed) return;
    if (!asked) { this.retry(path); return; }
    const failed = this.unanswered(path).filter(node => node === asked || !isStuck(node));
    for (const node of failed) this.request(node, node === asked ? ++this.wishes : 0);
    if (failed.length) this.changed();
  }
  /** Tries folders again that did not answer. Nobody has asked for it, so one that keeps failing only has its turn once in a while. */
  private retry(path: string): readonly TreeNode[] {
    const now = performance.now(), failed = this.unanswered(path).filter(node => now >= node.retryAt && !isStuck(node));
    for (const node of failed) { node.retryAt = now + RETRY_PAUSE_MS; this.request(node); }
    if (failed.length) this.changed();
    return failed;
  }
  /** The folders on screen that did not answer, in the drive, share or server that holds `path`. Nobody asks them at the moment. */
  private unanswered(path: string): readonly TreeNode[] {
    const volume = volumeRoot(path)?.toLowerCase();
    return this.rows().map(row => row.node).filter(node => node.error !== null && isUnanswered(node.error) && volumeRoot(node.path)?.toLowerCase() === volume && !this.isReading(node));
  }

  expand(node: TreeNode) {
    if (node.expanded) return;
    this.open(node, ++this.wishes);
    this.changed();
  }
  private open(node: TreeNode, wish = 0) { node.expanded = true; this.request(node, wish); }

  collapse(node: TreeNode) {
    if (!node.expanded) return;
    // Opening it again reads it again, so an error ends here.
    node.expanded = false; node.error = null; node.retryAt = 0;
    this.forget(value => isWithin(value, node));
    if (this.walk && isWithin(this.walk.node, node)) this.walk = null;
    if (this.forest && isWithin(this.forest.cursor, node)) this.forest.cursor = node;
    this.changed();
  }
  toggle(node: TreeNode) { if (node.expanded) this.collapse(node); else if (!isLeaf(node)) this.expand(node); }

  moveTo(node: TreeNode) {
    if (!this.forest) return;
    if (this.walk?.stuck) this.walk = null;
    this.reach(node);
  }

  /** Reads every open folder on screen again. */
  refresh() {
    if (this.disposed) return;
    for (const { node } of this.rows()) if (node.expanded || isLeaf(node) && this.isTarget(node)) this.request(node);
    this.changed();
  }

  /** Ends the running read and drops the waiting ones; false when there was none. */
  cancel(): boolean {
    if (!this.busy) return false;
    for (const { node } of [this.giveUp() ?? [], this.queue.splice(0)].flat()) if (node.children === null) node.expanded = false;
    this.walk = null;
    this.changed();
    return true;
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.queue.length = 0; this.running = null; this.walk = null;
    clearTimeout(this.preempt);
    this.listeners.clear();
    if (this.opened) void this.api.close({ treeId: this.treeId, generation: nextGeneration() }).catch(() => { /* The idle limit ends the worker. */ });
  }

  // ---- All reads go through here. ----

  private request(node: TreeNode, wish = 0) {
    const running = this.running?.read, waiting = this.queue.find(read => read.node === node);
    // The answer is under way. Only what nobody waits for is read again after that: the folder can have changed since.
    if (wish && running?.node === node) running.wish = wish;
    else if (waiting) waiting.wish = Math.max(waiting.wish, wish);
    else this.queue.push({ node, wish });
    this.pump();
  }
  /** It has its turn again, before all others that are as urgent. */
  private putBack(read: Read) {
    const { queue } = this, again = queue.findIndex(waiting => waiting.node === read.node);
    if (again >= 0) queue.splice(again, 1);
    queue.unshift(read);
  }
  /** Ends the running read, if there is one. */
  private giveUp(): Read | undefined {
    const running = this.running;
    this.running = null;
    clearTimeout(this.preempt);
    if (running) void this.api.cancel(running.identity).catch(() => { /* Already over. */ });
    return running?.read;
  }
  private forget(gone: (node: TreeNode) => boolean, forest = this.forest) {
    if (forest) forest.queue = forest.queue.filter(read => !gone(read.node));
    if (!this.running || !gone(this.running.read.node)) return;
    this.giveUp();
    this.pump();
  }

  // One read at a time. What the person has asked for last goes first, and does
  // not wait long for a folder that answers slowly: that one is read again after it.
  private pump() {
    clearTimeout(this.preempt);
    const { queue } = this;
    if (this.disposed || !queue.length) return;
    const read = queue.reduce((first, other) => other.wish > first.wish ? other : first);
    if (this.running) {
      if (read.wish <= this.running.read.wish) return;
      const left = PREEMPT_MS - (performance.now() - this.running.since);
      if (left > 0) { this.preempt = setTimeout(() => { this.pump(); this.changed(); }, left); return; }
      this.putBack(this.running.read);
    }
    queue.splice(queue.indexOf(read), 1);
    const identity = { treeId: this.treeId, generation: nextGeneration() };
    this.running = { read, identity, since: performance.now() };
    this.opened = true;
    const settle = (apply: () => void) => {
      if (this.disposed || this.running?.identity !== identity) return;
      this.running = null;
      apply();
      this.pump();
      this.changed();
    };
    void this.api.read(identity, read.node.path).then(
      reply => settle(() => this.accept(read.node, reply)),
      (error: unknown) => settle(() => this.fail(read.node, toFaultCode(error))));
  }

  private accept(node: TreeNode, reply: TreeFolders) {
    const known = new Map(node.children?.map(child => [child.name, child]));
    // A name Windows would read as something else has no path to open it by.
    node.children = reply.folders.filter(name => isPlainName(name, node.path)).map(name => known.get(name) ?? folder(name, childPath(node.path, name), node));
    node.capped = reply.capped; node.error = null; node.retryAt = 0;
    if (isLeaf(node)) node.expanded = false;
    const kept = new Set(node.children);
    const gone = (value: TreeNode): boolean => {
      for (let at = value; at.parent; at = at.parent) if (at.parent === node) return !kept.has(at);
      return false;
    };
    this.forget(gone);
    if (this.walk && gone(this.walk.node)) this.walk = null;
    if (this.forest && gone(this.forest.cursor)) this.forest.cursor = node;
    if (this.walk?.node === node) this.step();
    this.trim();
  }
  private fail(node: TreeNode, told: FaultCode) {
    if (this.walk?.node === node) { this.walk.stuck = true; this.reach(node); }
    // On a server the person has closed the question for the password.
    const code = told === 'cancelled' && isRemotePath(node.path) ? 'login_needed' : told;
    // Cancelled by the backend (the app is closing), not by the person: nothing to say.
    if (code === 'cancelled' || code === 'stale_request') { if (node.children === null) node.expanded = false; return; }
    node.error = code;
    this.passThrough(node);
    // The folder is gone, so the one that shows it is out of date.
    if (code === 'not_found' && node.parent) this.request(node.parent);
  }
  private trim() {
    let count = 0;
    const closed: TreeNode[] = [], stack: TreeNode[] = [...this.forests.values()].flatMap(forest => forest.outside ? [forest.root, forest.outside] : [forest.root]);
    for (let node = stack.pop(); node; node = stack.pop()) {
      count++;
      if (!node.expanded && node.children?.length) closed.push(node);
      for (const child of node.children ?? []) stack.push(child);
    }
    if (count > MAX_TREE_NODES) for (const node of closed) node.children = null;
  }
}
