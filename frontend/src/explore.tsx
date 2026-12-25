'use client';

import { Suspense, useEffect, useMemo, useRef, useState } from 'react';
import Link from 'next/link';
import { useSearchParams } from 'next/navigation';
import { Card } from './card';
import { catalogKind, catalogTypes, kindUrl, selectCatalog, type CatalogKind } from './catalog';
import { useSession } from './session';
import { ErrorMessage, Loading, useResource, type Block, type Starter } from './shared';
import { Button, Icon, PageBar, Select } from './ui';

type Item = Starter | Block;
type Props = { kind: CatalogKind | ''; items?: Item[] };

export function Explore(props: Props) {
  // The cached page can't know the query string, so it holds the whole list until the browser reads it.
  return <Suspense fallback={<Registry {...props} query="" owner="" />}><FromUrl {...props} /></Suspense>;
}
function FromUrl(props: Props) {
  const params = useSearchParams();
  return <Registry {...props} query={params.get('q') || ''} owner={params.get('owner') || ''} />;
}

function Registry({ kind, items, query, owner }: Props & { query: string; owner: string }) {
  const { session } = useSession();
  const [text, setText] = useState(query);
  const [mine, setMine] = useState(false);
  const [sort, setSort] = useState('');
  const [shown, setShown] = useState(items);
  const written = useRef(query);
  const input = useRef<HTMLInputElement>(null);
  const url = (path: string, q = query, by = owner) => { const params = new URLSearchParams({ ...(q && { q }), ...(by && { owner: by }) }); return `${path}${params.size ? `?${params}` : ''}`; };
  const here = kind ? kindUrl(kind) : '/explore';

  // Typing settles into the URL, and the URL drives the search. A link or Back changes the URL first, so the field follows.
  useEffect(() => {
    if (text === written.current) return;
    const timer = window.setTimeout(() => { written.current = text; window.history.replaceState(null, '', url(here, text)); }, 180);
    return () => window.clearTimeout(timer);
  });
  useEffect(() => { if (query !== written.current) { written.current = query; setText(query); } }, [query]);
  useEffect(() => { if (window.location.hash === '#search') input.current?.focus(); }, []);

  const publisher = mine ? session.actor?.id || '' : owner;
  const search = url('', query, publisher);
  const registry = useResource<Item[]>(`/api/v1/search${search}`, search ? undefined : items);
  // Keep the last results on screen while the next ones load.
  useEffect(() => { if (registry.data) setShown(registry.data); }, [registry.data]);
  // Ranking takes the server a second or two, so items that contain the words come first until it answers.
  const results = useMemo(() => {
    const has = (item: Item) => Number([item.id, item.name, item.description, ...('tags' in item ? item.tags : [])].join(' ').toLowerCase().includes(query.trim().toLowerCase()));
    return selectCatalog(registry.data ?? [...(shown ?? [])].sort((a, b) => has(b) - has(a)), '', publisher, 'relevance');
  }, [registry.data, shown, publisher, query]);
  const order = sort || (query ? 'relevance' : 'updated');
  const visible = useMemo(() => selectCatalog(results, kind, '', order), [results, kind, order]);
  const type = catalogTypes.find(type => type.kind === kind);

  return <>
    <PageBar title={type?.plural || 'Explore'}><Link className="button" href={kind ? `/new?type=${kind}` : '/new'}><Icon name="plus" size={16} />Publish</Link></PageBar>
    <div className="page">
      <p className="lead">{type ? `${type.description} ${type.detail}` : 'Starters, genes, ISIs and functions, made by Carbons and Silicons. Pick one and make it yours.'}</p>
      <div className="tools">
        <label className="search"><span className="sr-only">Search the registry</span><Icon name="search" size={16} /><input ref={input} id="search" type="search" value={text} onChange={event => setText(event.currentTarget.value)} placeholder="Search names, ideas, or something you need…" autoComplete="off" /></label>
        <Select label="Sort publications" value={order} onChange={event => setSort(event.currentTarget.value)} options={[...(query ? [{ value: 'relevance', label: 'Best match' }] : []), { value: 'updated', label: 'Recently updated' }, { value: 'downloads', label: 'Most downloaded' }, { value: 'name', label: 'Name, A–Z' }]} />
      </div>
      <div className="filters">
        <nav className="tabs" aria-label="Filter by type">
          <Link href={url('/explore')} aria-current={!kind ? 'page' : undefined}>Everything<span>{results.length}</span></Link>
          {catalogTypes.map(type => <Link key={type.kind} href={url(kindUrl(type.kind))} aria-current={kind === type.kind ? 'page' : undefined}>{type.plural}<span>{results.filter(item => catalogKind(item) === type.kind).length}</span></Link>)}
        </nav>
        {session.actor?.id && <Button aria-pressed={mine} onClick={() => setMine(value => !value)}>Only mine</Button>}
      </div>
      {owner && !mine && <p className="notice">Published by {owner}<Link className="button" href={url(here, query, '')}>Clear filter</Link></p>}
      {registry.error ? <ErrorMessage error={registry.error} retry={registry.refetch} /> : registry.loading && !shown ? <Loading>Loading the registry…</Loading> : <>
        <p className="sr-only" role="status">{registry.loading ? 'Searching' : `${visible.length} ${visible.length === 1 ? 'publication' : 'publications'}`}</p>
        {visible.length ? <div className="cards" aria-busy={registry.loading}>{visible.map(item => <Card key={item.id} item={item} />)}</div>
          : <div className="empty"><h2>{query || publisher ? 'Nothing matches yet' : `No ${type?.plural || 'publications'} yet`}</h2><p>{query || publisher ? 'Try another word, or look through everything.' : `Be the first to share ${type ? `a${type.kind === 'isi' ? 'n' : ''} ${type.kind === 'isi' ? 'ISI' : type.kind}` : 'one'}.`}</p>{query || publisher ? <Link className="button" href="/explore">Show everything</Link> : <Link className="button primary" href={kind ? `/new?type=${kind}` : '/new'}>Publish</Link>}</div>}
      </>}
    </div>
  </>;
}
