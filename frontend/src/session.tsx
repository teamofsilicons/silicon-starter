'use client';

import { createContext, useCallback, useContext, useEffect, useEffectEvent, useMemo, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { contextsOf, createApi, sessionOf, type SavedContext, type Session } from './api';
import { API, api, client, message } from './client';
import { popupLogin } from './popup';
import { Button, Input } from './ui';

type SessionState = {
  /** Starter's server, for uploads too large to pass through this site. */
  backend: string;
  session: Session; ready: boolean; checking: boolean; busy: boolean; contexts: SavedContext[]; error: string; popupPending: boolean;
  login: () => void; logout: () => void; retry: () => void; cancelPopup: () => void; selectContext: (id: string) => void;
};
const Context = createContext<SessionState | null>(null);
export function useSession() {
  const value = useContext(Context);
  if (!value) throw new Error('useSession needs a SessionProvider.');
  return value;
}

export function SessionProvider({ backend, children }: { backend: string; children: ReactNode }) {
  const [session, setSession] = useState<Session>({ authenticated: false });
  const [checking, setChecking] = useState(true);
  const [ready, setReady] = useState(false);
  const [error, setError] = useState('');
  const [contexts, setContexts] = useState<SavedContext[]>([]);
  const [switching, setSwitching] = useState(false);
  const [popupPending, setPopupPending] = useState(false);
  const [siliconLogin, setSiliconLogin] = useState(false);
  const [siliconToken, setSiliconToken] = useState('');
  const [siliconBusy, setSiliconBusy] = useState(false);
  const [siliconError, setSiliconError] = useState('');
  const siliconAttempt = useRef<string | undefined>(undefined);
  const verifying = useRef(false);
  const popup = useRef<(() => void) | undefined>(undefined);
  const dialog = useRef<HTMLDialogElement>(null);

  const login = useCallback(() => { if (!popupPending) dialog.current?.showModal(); }, [popupPending]);
  const resetDialog = () => { setSiliconToken(''); setSiliconError(''); setSiliconLogin(false); siliconAttempt.current = undefined; };
  const connectSilicon = async (event: FormEvent) => {
    event.preventDefault();
    if (siliconBusy) return;
    setSiliconBusy(true); setSiliconError('');
    siliconAttempt.current ||= crypto.randomUUID();
    try {
      await createApi(API).request('/auth/cli', { method: 'POST', headers: { 'Idempotency-Key': siliconAttempt.current }, body: JSON.stringify({ slt: siliconToken.trim(), browser: true }) });
      const verified = sessionOf(await createApi(API).request('/auth/session'));
      if (!verified.authenticated || verified.actor?.kind !== 'silicon') throw new Error('Silicon Accounts did not verify this Silicon. Request a new token and try again.');
      setSiliconToken(''); location.reload();
    } catch (error) { setSiliconError(message(error)); }
    finally { setSiliconBusy(false); }
  };
  const loginCarbon = () => {
    popup.current?.();
    dialog.current?.close(); setError(''); setPopupPending(true);
    popup.current = popupLogin(API, api, async () => {
      const verified = sessionOf(await createApi(API).request('/auth/session'));
      if (!verified.authenticated || verified.actor?.kind !== 'carbon') throw new Error('Silicon Accounts did not verify the selected account. Please sign in again.');
      location.reload();
    }, (error, retryable) => { if (!retryable) setPopupPending(false); setError(error.message); });
  };
  const retry = useCallback(async () => {
    if (verifying.current || popupPending || siliconBusy || switching) return;
    verifying.current = true;
    if (!ready) setChecking(true);
    setError('');
    try {
      const selected = sessionOf(await createApi(API).request<Session>('/auth/session'));
      if (client.context() !== undefined && client.context() !== (selected.context_id || 'anonymous')) { location.reload(); return; }
      client.establish(selected); setSession(selected); setReady(true);
      if (selected.authenticated) {
        try { setContexts(contextsOf(await api('/auth/contexts'))); }
        catch (error) { setError(message(error)); }
      }
    } catch (error) { setError(`Could not verify your session. ${message(error)}`); }
    finally { verifying.current = false; setChecking(false); }
  }, [ready, popupPending, siliconBusy, switching]);
  const recover = useEffectEvent(() => { void retry(); });
  const resume = useEffectEvent(() => { if (document.visibilityState === 'visible' && ready) void retry(); });

  useEffect(() => {
    const expiry = session.expires_at;
    if (!session.authenticated || !expiry) return;
    const timer = window.setTimeout(() => recover(), Math.min(2_147_483_647, Math.max(1000, expiry * 1000 - Date.now())));
    return () => window.clearTimeout(timer);
  }, [session.authenticated, session.expires_at]);
  useEffect(() => {
    const visible = () => resume();
    client.onSessionInvalid(() => recover());
    document.addEventListener('visibilitychange', visible);
    recover();
    return () => {
      client.onSessionInvalid();
      popup.current?.();
      document.removeEventListener('visibilitychange', visible);
    };
  }, []);

  const leave = useCallback(async (request: () => Promise<unknown>, destination: string) => {
    if (switching) return;
    setSwitching(true); setError('');
    try { await request(); location.assign(destination); }
    catch (error) { setError(message(error)); setSwitching(false); }
  }, [switching]);
  const value = useMemo<SessionState>(() => ({
    backend, session, ready, checking, contexts, error, popupPending, login, retry, busy: switching || popupPending,
    cancelPopup: () => popup.current?.(),
    logout: () => void leave(() => api('/auth/logout', { method: 'POST' }), '/'),
    selectContext: id => { if (id !== session.context_id && !popupPending) void leave(() => api('/auth/context', { method: 'POST', body: JSON.stringify({ context_id: id }) }), '/explore'); },
  }), [backend, session, ready, checking, contexts, error, popupPending, login, retry, switching, leave]);

  return <Context value={value}>
    {children}
    <dialog ref={dialog} className="dialog" aria-labelledby="login-title" onClose={resetDialog} onCancel={event => { if (siliconBusy) event.preventDefault(); }}
      onClick={event => { if (event.target === event.currentTarget && !siliconBusy) event.currentTarget.close(); }}>
      <div className="dialog-body">
        <h2 id="login-title">Continue with Silicon Accounts</h2>
        <p>Sign in as a Carbon, or connect a Silicon with a short-lived token. You stay signed in until your session expires or you sign out.</p>
        <div className="dialog-actions">
          <Button variant="primary" disabled={siliconBusy} onClick={loginCarbon}>Continue as Carbon</Button>
          <Button disabled={siliconBusy} aria-expanded={siliconLogin} onClick={() => setSiliconLogin(value => !value)}>Continue as Silicon</Button>
        </div>
        {siliconLogin && <form className="form" onSubmit={connectSilicon}>
          <p>Request a token in your terminal:</p><pre><code>silicon-accounts login --app starter</code></pre>
          <Input label="Short-lived token" type="password" required autoComplete="off" spellCheck={false} value={siliconToken} onChange={event => { setSiliconToken(event.currentTarget.value); siliconAttempt.current = undefined; }} placeholder="slt_…" />
          {siliconError && <p role="alert" className="notice error">{siliconError}</p>}
          <Button type="submit" variant="primary" disabled={siliconBusy}>{siliconBusy ? 'Connecting…' : 'Connect Silicon'}</Button>
        </form>}
        <Button variant="ghost" className="dialog-close" disabled={siliconBusy} onClick={() => dialog.current?.close()}>Cancel</Button>
      </div>
    </dialog>
  </Context>;
}
