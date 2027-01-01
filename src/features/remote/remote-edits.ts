import { useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { IpcFault, toFaultCode, type FaultCode } from '../../shared/fault';
import { EDITS_EVENT } from '../../shared/push-events';
import { beginEdit, listEdits, type EditList, type Editor, type EditView, type LostEdit } from '../../shared/remote-edit-ipc';
import { editFolder, editServer } from './edit-view';
import { Followed } from './followed';
import { connect } from './remote-client';
import { noteServers } from './server-changes';

export interface EditService {
  listen(changed: () => void): Promise<unknown>;
  list(): Promise<EditList | null>;
  begin(path: string, editor: Editor): Promise<EditView>;
}

type Reading = { readonly list: EditList | null } | { readonly fault: FaultCode };

/** What the dialogs about edits show. The question about two versions can be asked from the list, and comes back to it. */
export type EditDialogs = { readonly list: boolean; readonly conflict: string | null };

/** The files on servers that are edited on this PC, as the core knows them, and the dialogs about them. */
export class RemoteEditList {
  private edits: readonly EditView[] = [];
  private lostFiles: readonly LostEdit[] = [];
  private unread: FaultCode | null = null;
  private dialogs: EditDialogs = { list: false, conflict: null };
  private readonly listeners = new Set<() => void>();
  private readonly uploaded = new Set<(folder: string) => void>();
  private readonly followed: Followed<Reading>;

  constructor(private readonly service: EditService) {
    this.followed = new Followed({ listen: changed => service.listen(changed), read: () => this.read() }, reading => this.arrived(reading));
  }

  readonly current = (): readonly EditView[] => this.edits;
  /** Files that nobody knows the server of any more. */
  readonly lost = (): readonly LostEdit[] => this.lostFiles;
  /** Why the list could not be read the last time. What was known before stays. */
  readonly fault = (): FaultCode | null => this.unread;
  readonly shown = (): EditDialogs => this.dialogs;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** `listener` is called with the folder on a server into which something was uploaded. Returns what ends that. */
  onUploaded(listener: (folder: string) => void): () => void {
    this.uploaded.add(listener);
    return () => { this.uploaded.delete(listener); };
  }

  /**
   * After the start of the app: shows what an earlier run has left. Nobody hears of changes when no file was ever edited here. An editor
   * that still has one open can make its copy again at any time, and the core tells that.
   */
  async look(): Promise<void> {
    const left = await this.read();
    if ('list' in left && left.list === null) return;
    await this.followed.start();
    if (this.unread || this.lostFiles.length || this.edits.some(edit => edit.state.kind === 'leftover')) this.show({ list: true });
  }

  /** Looks at the copies as they are now. */
  refresh(): Promise<void> { return this.followed.refresh(); }

  /** Opens a file in an editor, or shows what the person has to decide first. `isAnother` tells whether its server is another one since the person has chosen it. */
  async begin(path: string, editor: Editor, isAnother = noteServers(path)): Promise<void> {
    await this.followed.start();
    if (isAnother()) throw new IpcFault('server_changed');
    const edit = await this.service.begin(path, editor);
    if (!edit.leftover && edit.state.kind !== 'conflict') return;
    // The dialogs show what is in the list.
    await this.followed.read();
    this.show(edit.state.kind === 'conflict' ? { conflict: edit.id } : { list: true });
  }

  show(dialogs: Partial<EditDialogs>): void {
    this.dialogs = { ...this.dialogs, ...dialogs };
    this.tell();
  }

  private read(): Promise<Reading> {
    return this.service.list().then(list => ({ list }), (error: unknown) => ({ fault: toFaultCode(error) }));
  }

  private arrived(reading: Reading): void {
    this.unread = 'fault' in reading ? reading.fault : null;
    if ('fault' in reading) { this.tell(); return; }
    const before = this.edits, next = reading.list?.edits ?? [];
    this.edits = next;
    this.lostFiles = reading.list?.lost ?? [];
    this.tell();
    const folders = new Set<string>();
    for (const edit of before) {
      const now = next.find(({ id }) => id === edit.id);
      // One that has ended can have been uploaded at the last moment.
      if (now ? now.uploadedAtMs !== edit.uploadedAtMs : edit.unsent || edit.state.kind === 'uploading') folders.add(editFolder(edit));
    }
    for (const folder of folders) for (const listener of [...this.uploaded]) listener(folder);
  }

  private tell(): void { for (const listener of [...this.listeners]) listener(); }
}

export const remoteEdits = new RemoteEditList({ listen: changed => listen(EDITS_EVENT, changed), list: listEdits, begin: beginEdit });

/** Does something with an edit that needs its server. Whoever wants it now is asked what a login takes. */
export async function onServer(edit: EditView, action: (id: string) => Promise<void>): Promise<void> {
  await connect(editServer(edit), 'ask');
  await action(edit.id);
}

export const useRemoteEdits = (): readonly EditView[] => useSyncExternalStore(remoteEdits.subscribe, remoteEdits.current, remoteEdits.current);
export const useLostEdits = (): readonly LostEdit[] => useSyncExternalStore(remoteEdits.subscribe, remoteEdits.lost, remoteEdits.lost);
export const useEditListFault = (): FaultCode | null => useSyncExternalStore(remoteEdits.subscribe, remoteEdits.fault, remoteEdits.fault);
export const useEditDialogs = (): EditDialogs => useSyncExternalStore(remoteEdits.subscribe, remoteEdits.shown, remoteEdits.shown);
