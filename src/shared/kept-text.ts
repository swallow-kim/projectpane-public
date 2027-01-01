// Texts that are kept on this PC beside the project files.

/** What is stored for each key, so that it is read only once and nothing is written as long as nothing changes. */
const known = new Map<string, string>();

/** The text kept for `key`, or an empty one. */
export function keptText(key: string): string {
  let text = known.get(key);
  if (text === undefined) {
    try { text = globalThis.localStorage.getItem(key) ?? ''; } catch { text = ''; }
    known.set(key, text);
  }
  return text;
}

/** An empty text removes the one that is kept. */
export function keepText(key: string, text: string): void {
  if (keptText(key) === text) return;
  known.set(key, text);
  try {
    if (text) globalThis.localStorage.setItem(key, text);
    else globalThis.localStorage.removeItem(key);
  } catch { /* It is known for this run only. */ }
}
