import { useCallback, useEffect, useMemo, useState } from 'react';
import { useSession } from './session';

const store = (action: (storage: Storage) => string | null | void) => { try { return action(sessionStorage) ?? null; } catch { return null; } };
export const typedKey = (account: string, name: string) => `starter:typed:${account}:${name}`;

/**
 * Text that a person types. When a sign-in ends, the page loads again, and the text must still be there after the next
 * sign-in: it stays in this tab until it is sent, and only the same account sees it.
 */
export function useTyped(name: string) {
  const { session } = useSession();
  const key = session.actor && typedKey(session.actor.uuid, name);
  const [value, fill] = useState('');
  const [kept, setKept] = useState(false);
  useEffect(() => {
    const saved = key ? store(storage => storage.getItem(key)) : null;
    if (saved !== null) { fill(saved); setKept(true); }
  }, [key]);
  const type = useCallback((text: string) => {
    fill(text); setKept(true);
    if (key) store(storage => storage.setItem(key, text));
  }, [key]);
  const forget = useCallback(() => { setKept(false); if (key) store(storage => storage.removeItem(key)); }, [key]);
  // `fill` shows a text that nobody typed here.
  return useMemo(() => ({ value, kept, type, fill, forget }), [value, kept, type, forget]);
}
