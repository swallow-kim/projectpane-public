import { useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { EDITS_EVENT } from '../../shared/push-events';
import { beginEdit, listEdits, type Editor, type EditView } from '../../shared/remote-edit-ipc';
import { editFolder, editServer } from './edit-view';
import { Followed } from './followed';
import { connect } from './remote-client';

export interface EditService {
  listen(changed: () => void): Promise<unknown>;
  list(): Promise<readonly EditView[]>;
  begin(path: string, editor: Editor): Promise<EditView>;
}

/** What the dialogs about edits show. The question about two versions can be asked from the list, and comes back to it. */
export type EditDialogs = { readonly list: boolean; readonly conflict: string | null };

/** The files on servers that are edited on this PC, as the core knows them, and the dialogs about them. */
export class RemoteEditList {
  private edits: readonly EditView[] = [];
  private dialogs: EditDialogs = { list: false, conflict: null };
  private readonly listeners = new Set<() => void>();
  private readonly uploaded = new Set<(folder: string) => void>();
  private readonly followed: Followed<readonly EditView[]>;

  constructor(private readonly service: EditService) {
    this.followed = new Followed({ listen: changed => service.listen(changed), read: () => service.list() }, edits => this.arrived(edits));
  }

  readonly current = (): readonly EditView[] => this.edits;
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

  /** After the start of the app: shows what an earlier run has left. Nobody hears of changes as long as there is nothing. */
  async look(): Promise<void> {
    const left = await this.service.list();
    if (!left.length) return;
    await this.followed.start();
    if (this.edits.some(edit => edit.state.kind === 'leftover')) this.show({ list: true });
  }

  /** An editor can make a copy again after its edit has ended. Only a look at the disk finds that, so it is asked for when the person comes back. */
  async refresh(): Promise<void> { if (this.isFollowed) await this.followed.refresh(); }

  /** Opens a file in an editor, or shows what the person has to decide first. */
  async begin(path: string, editor: Editor): Promise<void> {
    this.isFollowed = true;
    await this.followed.start();
    const edit = await this.service.begin(path, editor);
    if (edit.state.kind !== 'leftover' && edit.state.kind !== 'conflict') return;
    // The dialogs show what is in the list.
    await this.followed.read();
    this.show(edit.state.kind === 'conflict' ? { conflict: edit.id } : { list: true });
  }

  show(dialogs: Partial<EditDialogs>): void {
    this.dialogs = { ...this.dialogs, ...dialogs };
    this.tell();
  }

  private isFollowed = false;

  private arrived(next: readonly EditView[]): void {
    const before = this.edits;
    this.edits = next;
    if (next.length) this.isFollowed = true;
    this.tell();
    const folders = new Set<string>();
    for (const edit of before) {
      const now = next.find(({ id }) => id === edit.id);
      // One that has ended can have been uploaded at the last moment.
      if (now ? now.uploadedAtMs !== edit.uploadedAtMs : edit.unsent || edit.state.kind === 'uploading') folders.add(editFolder(now ?? edit));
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
export const useEditDialogs = (): EditDialogs => useSyncExternalStore(remoteEdits.subscribe, remoteEdits.shown, remoteEdits.shown);
