import type { NextRequest } from 'next/server';
import { starterBackend } from '../../../endpoints';

type Result = { attempt?: { attempt_id: string; popup: boolean; return_to: string }; can_retry?: boolean };

/** Where Silicon Accounts sends people back. Starter's server finishes the sign-in and sets its cookie. */
export async function GET(request: NextRequest) {
  const query = request.nextUrl.searchParams;
  const state = query.get('state');
  let result: Result = {}, complete = false, status = 502;
  const headers = new Headers({ 'cache-control': 'no-store', 'referrer-policy': 'no-referrer' });
  try {
    const response = await fetch(`${starterBackend()}/auth/callback`, {
      method: 'POST', cache: 'no-store', redirect: 'error', signal: AbortSignal.timeout(45_000),
      headers: { 'content-type': 'application/json', cookie: request.headers.get('cookie') || '' },
      body: JSON.stringify({ state, code: query.get('code'), error: query.get('error') }),
    });
    for (const cookie of response.headers.getSetCookie()) headers.append('set-cookie', cookie);
    result = await response.json();
    ({ ok: complete, status } = response);
  } catch (error) { console.error('Starter could not finish a sign-in:', error); }
  const { attempt } = result;
  if (complete && attempt && !attempt.popup) {
    headers.set('location', attempt.return_to);
    return new Response(null, { status: 303, headers });
  }
  headers.set('content-type', 'text/html; charset=utf-8');
  return new Response(page({
    complete, destination: attempt?.return_to || '/',
    message: attempt && { type: 'starter:login', attempt_id: attempt.attempt_id, status: complete ? 'complete' : 'error' },
    retry: attempt && result.can_retry && state ? `/auth/callback?${new URLSearchParams({ state })}` : undefined,
  }), { status, headers });
}

function page(outcome: { complete: boolean; destination: string; message?: object; retry?: string }) {
  const label = outcome.complete ? 'Signed in. You can close this window.'
    : outcome.retry ? 'Sign-in could not complete. Retry this attempt, or return to Starter.' : 'Sign-in could not complete. Return to Starter and sign in again.';
  // Escaping '<' keeps the data from ending the script element.
  const data = JSON.stringify(outcome).replaceAll('<', '\\u003c');
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta name="referrer" content="no-referrer"><title>Starter sign-in</title></head><body><p>${label}</p><p><a id="return" href="/">Return to Starter</a></p><p><a id="retry" hidden>Retry this login</a></p><script>
const { complete, destination, message, retry } = ${data};
history.replaceState(null, '', '/auth/callback');
document.getElementById('return').href = destination;
if (retry) { const link = document.getElementById('retry'); link.href = retry; link.hidden = false; }
if (window.opener && message) { window.opener.postMessage(message, location.origin); if (complete) window.close(); }
else if (complete) location.replace(destination);
</script></body></html>`;
}
