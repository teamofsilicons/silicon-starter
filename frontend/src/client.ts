import { createApi } from './api';

// This site's own address: `proxy.ts` passes the calls to Starter's server. Saved drafts are filed under it.
export const API = '';
export const client = createApi(API);
export const api = client.request;
export const message = (error: unknown) => error instanceof Error ? error.message : String(error);
/**
 * Sends a publication straight to Starter's server: an encoded ZIP is larger than Vercel passes on.
 * The session cookie stays with this site, so the server first gives a permission for this one request.
 */
export async function upload<T>(backend: string, path: string, init: { headers: Record<string, string>; body: string }): Promise<T> {
  const { permission } = await api<{ permission: string }>('/auth/upload', { method: 'POST' });
  return client.request<T>(path, { method: 'POST', credentials: 'omit', body: init.body, headers: { ...init.headers, 'x-starter-upload': permission } }, backend);
}
