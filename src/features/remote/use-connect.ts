import { useEffect, useRef, useState } from 'react';
import { connect } from './remote-client';

/**
 * Logs in to servers for something that waits for them, such as the folder
 * tree. `done` is called after each login, also after one that did not work:
 * who asks for a folder then is told why. `notStored` says that Windows did not
 * keep the password. Once that is gone its logins ask nothing any more.
 */
export function useConnect(done: (name: string) => void, notStored: () => void) {
  const [asking, setAsking] = useState<readonly string[]>([]);
  const now = useRef({ done, notStored });
  now.current = { done, notStored };
  const [gone] = useState(() => new AbortController());
  useEffect(() => () => gone.abort(), [gone]);
  return {
    /** The person was asked to log in there from here, or is about to be. */
    isAsking: (name: string) => asking.includes(name),
    /** Asks the person what it takes. */
    connect: (name: string) => {
      if (asking.includes(name)) return;
      setAsking(names => [...names, name]);
      void connect(name, 'ask', gone.signal).then(note => { if (note.notStored) now.current.notStored(); }, () => { /* `done` finds out why. */ })
        .finally(() => { setAsking(names => names.filter(other => other !== name)); now.current.done(name); });
    },
  };
}
