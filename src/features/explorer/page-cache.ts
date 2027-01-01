import { CACHE_PAGES, PAGE_SIZE, type Batch, type Entry } from '../../shared/contracts';

export class PageCache {
  private pages = new Map<number, readonly Entry[]>();
  clear() { this.pages.clear(); }
  get size() { return this.pages.size; }
  has(offset: number, length = PAGE_SIZE) { return (this.pages.get(offset)?.length ?? 0) >= length; }
  page(offset: number): readonly Entry[] | undefined { return this.pages.get(offset); }
  // Generic so a whole reply batch can be passed as well as a bare page.
  put<T extends Pick<Batch, 'offset' | 'entries'>>(batch: T) {
    if (batch.entries.length === 0) return;
    this.pages.delete(batch.offset);
    this.pages.set(batch.offset, batch.entries.length > PAGE_SIZE ? batch.entries.slice(0, PAGE_SIZE) : batch.entries);
    while (this.pages.size > CACHE_PAGES) {
      const oldest = this.pages.keys().next();
      if (oldest.done) break;
      this.pages.delete(oldest.value);
    }
  }
  /** The cached pages, oldest first. */
  entries(): [number, readonly Entry[]][] { return [...this.pages]; }
  /** The entries of these pages by their ids. */
  byId() { return new Map([...this.pages.values()].flatMap(page => page.map(entry => [entry.id, entry] as const))); }
  row(index: number) { return this.pages.get(Math.floor(index / PAGE_SIZE) * PAGE_SIZE)?.[index % PAGE_SIZE]; }
}
