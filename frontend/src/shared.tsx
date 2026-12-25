'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import { api, message } from './client';
import { useSession } from './session';
import { Button } from './ui';

export type Starter = { id: string; name: string; description: string; owner: string; owner_uuid: string; visibility: 'public' | 'private'; version: string; downloads: number; stars: number; updated_at: string; tags: string[]; yaml: string };
export type Version = { version: string; commit: string; notes: string; published_at: string };
export type Discussion = { id: string; parent_id?: string; author: string; body: string; created_at: string };
export type RepoFile = { path: string; content: string | null; size?: number; reason?: string };
export type Block = { id: string; kind: 'gene' | 'isi' | 'function'; name: string; description: string; owner: string; owner_uuid: string; visibility: 'public' | 'private'; version: string; downloads: number; updated_at: string };
export type BlockContent = { id: string; kind: Block['kind']; version: string; text?: string; archive_base64?: string };
export type Recipe = { schema: number; name?: string; description?: string; variables: { name: string; type: string; prompt?: string; default: unknown; when?: string; choices?: unknown }[]; files: { from: string; to: string }[]; build: string[] };
export type Repository = { commit: string | null; files: RepoFile[]; draft?: boolean; truncated?: boolean; template?: Recipe | null; template_error?: string | null };

export const downloadFile = (content: BlobPart, name: string, type: string) => {
  const url = URL.createObjectURL(new Blob([content], { type }));
  const anchor = document.createElement('a');
  anchor.href = url; anchor.download = name; anchor.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
};

/** A relative day. The cached page may have been rendered a few minutes earlier, so the two texts are allowed to differ. */
export function Ago({ date }: { date: string }) {
  const days = Math.max(0, Math.floor((Date.now() - +new Date(date)) / 86400000));
  return <time dateTime={date} suppressHydrationWarning>{days === 0 ? 'today' : days === 1 ? 'yesterday' : `${days} days ago`}</time>;
}

export function ErrorMessage(props: { error: unknown; retry?: () => void }) {
  return <div className="notice error" role="alert"><p>{message(props.error)}</p>{props.retry && <Button onClick={() => props.retry?.()}>Try again</Button>}</div>;
}
export const Loading = ({ children }: { children: string }) => <p className="loading" role="status">{children}</p>;

/** Reads the API once the session is known. `initial` is the server's public copy: it shows at once, and only a signed-in account, who may see more, reads it again. */
export function useResource<T>(path: string | false, initial?: T) {
  const { ready, session } = useSession();
  const [state, setState] = useState<{ path: string | false; data?: T; error?: unknown; loading: boolean }>({ path: false, loading: false });
  const pending = useRef<AbortController | null>(null);
  const refetch = useCallback(async () => {
    pending.current?.abort();
    if (!path) return;
    const controller = new AbortController();
    pending.current = controller;
    setState(previous => ({ path, data: previous.path === path ? previous.data : undefined, loading: true }));
    try {
      const data = await api<T>(path, { signal: controller.signal });
      if (!controller.signal.aborted) setState({ path, data, loading: false });
    } catch (error) {
      if (!controller.signal.aborted) setState({ path, error, loading: false });
    }
  }, [path]);
  const complete = initial !== undefined && !session.authenticated;
  useEffect(() => {
    if (ready && !complete) void refetch();
    return () => pending.current?.abort();
  }, [ready, complete, refetch]);
  const mutate = useCallback((data: T) => {
    pending.current?.abort();
    setState({ path, data, loading: false });
  }, [path]);
  const current = state.path === path ? state : { loading: !!path, data: undefined, error: undefined };
  const data = current.error ? undefined : current.data ?? initial;
  return { data, error: current.error, loading: current.loading && data === undefined, refetch, mutate };
}
