/**
 * Every Team of Silicons address the website uses. Nothing else spells one out.
 *
 * Servers answer on `backend.<app>.teamofsilicons.com`; pages people open are on
 * `<app>.teamofsilicons.com`. These are read on the server when they are needed, never
 * while building, so one build works for any company. Browser code calls only this site,
 * and `proxy.ts` passes those calls on; large uploads alone go straight to the server.
 */
function setting(name: string) {
  const value = process.env[name]?.trim().replace(/\/+$/, '');
  if (!value) return undefined;
  const url = URL.canParse(value) ? new URL(value) : undefined;
  const local = url?.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
  if (url?.origin !== value || !(url.protocol === 'https:' || local)) throw new Error(`${name} must be an https address without a path, or http on this machine.`);
  return value;
}
/** Starter's server. */
export const starterBackend = () => setting('SILICON_STARTER_BACKEND_URL')
  || (process.env.NODE_ENV === 'development' ? 'http://127.0.0.1:8080' : 'https://backend.starter.teamofsilicons.com');
export const starterPages = () => setting('SILICON_STARTER_URL') || 'https://starter.teamofsilicons.com';
export const starterInApps = () => `${setting('SILICON_APPS_URL') || 'https://apps.teamofsilicons.com'}/apps/starter`;
/** Another company's Accounts, when only its server is set; Accounts itself then names its pages. */
export const customAccountsBackend = () => setting('SILICON_ACCOUNTS_URL') ? undefined : setting('SILICON_ACCOUNTS_BACKEND_URL');
export const accountsPagesDefault = () => setting('SILICON_ACCOUNTS_URL') || 'https://accounts.teamofsilicons.com';
