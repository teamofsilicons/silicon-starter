import { cache } from 'react';
import { accountsPagesDefault, customAccountsBackend, starterBackend } from './endpoints';
import type { Block, Starter } from './shared';

// Anonymous reads only: these copies are cached and shared by every visitor.
const read = cache(async (url: string): Promise<unknown> => {
  // A build must not carry one company's registry to another, so pages fill in when first opened.
  if (process.env.NEXT_PHASE === 'phase-production-build') return undefined;
  try {
    const response = await fetch(url, { next: { revalidate: 60 }, signal: AbortSignal.timeout(8000) });
    return response.ok ? await response.json() : undefined;
  } catch { return undefined; }
});
export const load = <T,>(path: string) => read(`${starterBackend()}/api/v1/${path}`) as Promise<T | undefined>;

/** The public registry, without each starter's configuration, which no list shows. */
export const loadCatalog = async () => (await load<(Starter | Block)[]>('search'))?.map(item => 'yaml' in item ? { ...item, yaml: '' } : item);

/** Silicon Accounts' website, or undefined while a company's own Accounts has not named it. */
export async function accountsPages(): Promise<string | undefined> {
  const backend = customAccountsBackend();
  if (!backend) return accountsPagesDefault();
  const configuration = await read(`${backend}/.well-known/openid-configuration`) as { authorization_endpoint?: string } | undefined;
  const page = configuration?.authorization_endpoint;
  return page && URL.canParse(page) && /^https?:/.test(page) ? new URL(page).origin : undefined;
}
