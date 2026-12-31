/**
 * Something the core keeps, such as the open questions of logins. It is read at
 * the first use, and again each time the core says that something about servers
 * has changed.
 */
export class Followed<T> {
  private started: Promise<void> | null = null;
  private reading: Promise<void> | null = null;
  private next: Promise<void> | null = null;

  constructor(private readonly source: { readonly listen: (changed: () => void) => Promise<unknown>; readonly read: () => Promise<T> },
    private readonly arrived: (value: T) => void, private readonly failed: () => void = () => { /* The next change reads again. */ }) {}

  /** Resolves once changes are noticed and it has been read. */
  start(): Promise<void> {
    this.started ??= this.source.listen(() => { void this.read(); }).then(() => this.read(), error => {
      this.started = null;
      throw error;
    });
    return this.started;
  }

  /** As `start`, and reads again if that has been done already. */
  refresh(): Promise<void> { return this.started ? this.started.then(() => this.read()) : this.start(); }

  /** Resolves after a reading that has begun after this call. */
  read(): Promise<void> {
    if (this.reading) {
      this.next ??= this.reading.then(() => { this.next = null; return this.read(); });
      return this.next;
    }
    this.reading = this.source.read().then(value => { this.reading = null; this.arrived(value); }, () => { this.reading = null; this.failed(); });
    return this.reading;
  }
}
