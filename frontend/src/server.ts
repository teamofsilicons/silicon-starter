import { cache } from 'react';
import { backend } from './backend';
import type { Block, Starter } from './shared';

// Anonymous reads only: these copies are cached and shared by every visitor.
export const load = cache(async <T,>(path: string): Promise<T | undefined> => {
  try {
    const response = await fetch(`${backend}/api/v1/${path}`, { next: { revalidate: 60 }, signal: AbortSignal.timeout(8000) });
    return response.ok ? await response.json() as T : undefined;
  } catch { return undefined; }
}) as <T>(path: string) => Promise<T | undefined>;

/** The public registry, without each starter's configuration, which no list shows. */
export const loadCatalog = async () => (await load<(Starter | Block)[]>('search'))?.map(item => 'yaml' in item ? { ...item, yaml: '' } : item);
