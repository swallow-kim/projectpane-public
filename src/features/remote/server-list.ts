import { useEffect, useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { REMOTE_EVENT } from '../../shared/push-events';
import { desktop } from '../../shared/ipc';
import { listServers, type ServerList, type ServerRow } from '../../shared/remote-ipc';
import { Followed } from './followed';

export interface ServerListService {
  listen(changed: () => void): Promise<unknown>;
  list(): Promise<ServerList>;
}
/** `failed` when `list` is missing or may be out of date. */
export type KnownServers = { readonly list: ServerList | null; readonly failed: boolean };

/** The servers with the state of their connections, as the core knows them. */
export class Servers {
  private known: KnownServers = { list: null, failed: false };
  private readonly listeners = new Set<() => void>();
  private readonly followed: Followed<ServerList>;

  constructor(service: ServerListService) {
    this.followed = new Followed({ listen: changed => service.listen(changed), read: () => service.list() },
      list => this.change({ list, failed: false }), () => this.change({ ...this.known, failed: true }));
  }

  readonly current = (): KnownServers => this.known;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Resolves once the list is there or could not be read. */
  start(): Promise<void> {
    return this.followed.start().catch(() => this.change({ ...this.known, failed: true }));
  }

  /** Reads the list also when the core has told nothing: it does not notice a change of the ssh config. */
  refresh(): Promise<void> {
    return this.followed.refresh().catch(() => this.change({ ...this.known, failed: true }));
  }

  /** Whether anybody has asked for the list. */
  asked(): boolean { return this.known.list !== null || this.known.failed; }

  private change(next: KnownServers): void {
    if (JSON.stringify(next) === JSON.stringify(this.known)) return;
    this.known = next;
    for (const listener of [...this.listeners]) listener();
  }
}

export const servers = new Servers({ listen: changed => listen(REMOTE_EVENT, changed), list: listServers });

/** Nothing is asked before a component has `wanted` it, so nobody without servers pays for them. */
export function useServers(wanted: boolean): KnownServers {
  useEffect(() => { if (wanted && desktop) void servers.start(); }, [wanted]);
  return useKnownServers();
}

/** For a component that asks for the list itself. */
export const useKnownServers = (): KnownServers => useSyncExternalStore(servers.subscribe, servers.current, servers.current);

export const rowOf = (known: KnownServers, name: string | undefined): ServerRow | undefined => known.list?.servers.find(row => row.name === name);
