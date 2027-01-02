// Texts that are kept on this PC beside the project files.

/** What is stored for each key, so that it is read only once and nothing is written as long as nothing changes. */
const known = new Map<string, string>();
/** The keys of texts that could not be stored: they are only here. */
const unstored = new Set<string>();
if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
  // Another window has stored something.
  window.addEventListener('storage', () => { for (const key of known.keys()) if (!unstored.has(key)) known.delete(key); });
}

/** The text kept for `key`, or an empty one. */
export function keptText(key: string): string {
  let text = known.get(key);
  if (text === undefined) {
    try { text = globalThis.localStorage.getItem(key) ?? ''; } catch { text = ''; }
    known.set(key, text);
  }
  return text;
}

/** An empty text removes the one that is kept. False when it could not be stored: then it is known for this run only, and the next call tries it again. */
export function keepText(key: string, text: string): boolean {
  if (keptText(key) === text && !unstored.has(key)) return true;
  known.set(key, text);
  try {
    if (text) globalThis.localStorage.setItem(key, text);
    else globalThis.localStorage.removeItem(key);
    unstored.delete(key);
  } catch { unstored.add(key); }
  return !unstored.has(key);
}
