'use client';

import { useEffect, useRef, useState, type FormEvent } from 'react';
import Link from 'next/link';
import { useRouter, useSearchParams } from 'next/navigation';
import { blockDraftKey, blockDraftStore, type BlockDraft } from './block-draft';
import { catalogTypes, parseBlockId, selectedKind } from './catalog';
import { API, api, message, upload } from './client';
import { Command } from './copy-button';
import { blockUrl, ownerUrl, repoUrl } from './links';
import { PixelMark } from './pixel-mark';
import { Readme } from './readme';
import { useSession } from './session';
import { Ago, downloadFile, ErrorMessage, Loading, useResource, type Block, type BlockContent, type Starter } from './shared';
import { useTyped } from './typed';
import { Badge, Button, Icon, Input, PageBar, Select, Textarea } from './ui';

const typeOf = (kind: string) => catalogTypes.find(type => type.kind === kind)!;
const noun = (kind: string) => kind === 'isi' ? 'an ISI' : `a ${kind}`;
const hash = (path: string) => path.startsWith('#') ? path : '';

export type BlockInitial = { block?: Block; versions?: { version: string; published_at: string }[]; content?: BlockContent };

export function BlockPage({ id, initial }: { id: string; initial: BlockInitial }) {
  const { session } = useSession();
  const [version, setVersion] = useState('latest');
  const [error, setError] = useState('');
  const [downloading, setDownloading] = useState(false);
  const base = `/api/v1/blocks/${encodeURIComponent(id)}`;
  const block = useResource<Block>(base, initial.block);
  const versions = useResource<{ version: string; published_at: string }[]>(`${base}/versions`, initial.versions);
  const content = useResource<BlockContent>(!block.error && block.data?.kind === 'gene' && `${base}/content?version=${encodeURIComponent(version)}`, version === 'latest' ? initial.content : undefined);
  const download = async () => {
    setError(''); setDownloading(true);
    try {
      const value = await api<BlockContent>(`${base}/download?version=${encodeURIComponent(version)}`);
      const name = `${value.id}-${value.version.slice(0, 12)}`;
      if (value.kind === 'gene' && typeof value.text === 'string') downloadFile(value.text, `${name}.md`, 'text/markdown;charset=utf-8');
      else if (value.archive_base64) downloadFile(Uint8Array.from(atob(value.archive_base64), character => character.charCodeAt(0)), `${name}.zip`, 'application/zip');
      else throw new Error('The server returned no block content.');
    } catch (error) { setError(message(error)); }
    finally { setDownloading(false); }
  };
  const item = block.data;
  const canPublish = session.authenticated && !!session.actor && session.actor.uuid === item?.owner_uuid;
  return <>
    <PageBar title={item?.id || id}>
      {item && canPublish && <Link className="button" href={`${blockUrl(item.id)}/edit`}>{item.kind === 'gene' ? 'Edit gene' : 'Publish a version'}</Link>}
      {item && <Button variant="primary" disabled={downloading} onClick={download}><Icon name="download" size={16} />{downloading ? 'Downloading…' : `Download ${item.kind === 'gene' ? 'Markdown' : 'ZIP'}`}</Button>}
    </PageBar>
    <div className="page stack">
      {block.error ? <ErrorMessage error={block.error} retry={block.refetch} /> : !item ? <Loading>Loading…</Loading> : <>
        <section className="summary"><PixelMark id={item.id} /><div>
          <p className="lead">{item.description || typeOf(item.kind).detail}</p>
          <p className="meta"><Badge>{typeOf(item.kind).label}</Badge>{item.visibility === 'private' && <Badge>Private</Badge>}<Link href={ownerUrl(item.owner)}><code>{item.owner}</code></Link><span>{item.downloads.toLocaleString('en-US')} downloads</span><span>Updated <Ago date={item.updated_at} /></span></p>
        </div></section>
        <Command>{`starter download ${item.id}${version === 'latest' ? '' : `@${version}`}`}</Command>
        <Select label="Version" value={version} onChange={event => setVersion(event.currentTarget.value)} hint={<>Every published version stays available. Content hash: <code>{version === 'latest' ? item.version : version}</code></>}
          options={[{ value: 'latest', label: `Latest · ${item.version.slice(0, 12)}` }, ...(!versions.error ? versions.data ?? [] : []).map(entry => ({ value: entry.version, label: `${entry.version.slice(0, 12)} · ${new Date(entry.published_at).toLocaleDateString('en-US')}` }))]} />
        {!!versions.error && <ErrorMessage error={versions.error} retry={versions.refetch} />}{error && <ErrorMessage error={error} />}
        {item.kind === 'gene' ? content.error ? <ErrorMessage error={content.error} retry={content.refetch} /> : content.loading || !content.data ? <Loading>Loading gene…</Loading> : <section className="box"><header><h2>{item.id}.md</h2></header><div className="box-body"><Readme content={content.data.text || ''} link={hash} /></div></section>
          : <p className="notice">The ZIP holds <code>{item.kind === 'isi' ? 'isi.yaml' : 'function.yaml'}</code> and any files it needs. Each archive defines exactly one {typeOf(item.kind).label}.</p>}
      </>}
    </div>
  </>;
}

export function PublishBlock(props: { id?: string; initialKind?: Block['kind'] }) {
  const { ready, session } = useSession();
  if (!ready) return <><PageBar title="Publish" /><div className="page"><Loading>Checking your session…</Loading></div></>;
  // The account, not the sign-in: a draft has to be there after the next sign-in too. Until December 2026 it was the sign-in.
  const draftKey = blockDraftKey(API, session.actor?.uuid || 'anonymous', props.id);
  const formerKey = blockDraftKey(API, session.context_id || 'anonymous', props.id);
  return <BlockEditor key={draftKey} {...props} draftKey={draftKey} formerKey={formerKey} />;
}

function BlockEditor(props: { id?: string; initialKind?: Block['kind']; draftKey: string; formerKey: string }) {
  const { session, login, backend } = useSession();
  const router = useRouter();
  const account = session.actor;
  const [kind, setKind] = useState<Block['kind']>(props.initialKind || 'gene');
  const form = `block:${props.id || `new ${props.initialKind || ''}`}`;
  const id = useTyped(`${form}:id`), name = useTyped(`${form}:name`), description = useTyped(`${form}:description`), text = useTyped(`${form}:text`);
  const [visibility, setVisibility] = useState('public');
  const [archive, setArchive] = useState<File>();
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const [pending, setPending] = useState<BlockDraft>();
  const [restoring, setRestoring] = useState(true);
  const { fill: fillId } = id, { fill: fillName } = name, { fill: fillDescription } = description, { fill: fillText } = text;
  const active = useRef(false);
  const submitting = useRef(false);
  const existing = useResource<Block>(props.id ? `/api/v1/blocks/${encodeURIComponent(props.id)}` : false);
  const existingContent = useResource<BlockContent>(props.id && !existing.error && existing.data?.kind === 'gene'
    ? `/api/v1/blocks/${encodeURIComponent(props.id)}/content` : false);

  useEffect(() => {
    active.current = true;
    let cancelled = false;
    const read = async () => {
      const draft = await blockDraftStore(props.draftKey, 'read');
      const former = draft ? undefined : await blockDraftStore(props.formerKey, 'read');
      if (!former) return draft;
      await blockDraftStore(props.draftKey, 'write', former);
      await blockDraftStore(props.formerKey, 'remove');
      return former;
    };
    void read().then(draft => {
      if (cancelled) return;
      if (draft) {
        setPending(draft);
        const body = draft.body, identifier = parseBlockId(String(body.id));
        setKind(identifier.kind); fillId(identifier.name);
        fillName(String(body.name || '')); fillDescription(String(body.description || ''));
        setVisibility(String(body.visibility)); fillText(String(body.text || ''));
      }
      setRestoring(false);
    }).catch(error => { if (!cancelled) setError(message(error)); });
    return () => { cancelled = true; active.current = false; };
  }, [props.draftKey, props.formerKey, fillId, fillName, fillDescription, fillText]);

  useEffect(() => {
    const current = existing.data;
    if (restoring || pending || existing.error || !current || existingContent.error) return;
    if (current.kind === 'gene' && !existingContent.data) return;
    setKind(current.kind); fillId(parseBlockId(current.id).name); setVisibility(current.visibility);
    if (!name.kept) fillName(current.name);
    if (!description.kept) fillDescription(current.description);
    if (!text.kept) fillText(existingContent.data?.text || '');
  }, [existing.data, existing.error, existingContent.data, existingContent.error, pending, restoring, name.kept, description.kept, text.kept, fillId, fillName, fillDescription, fillText]);

  const discard = async () => {
    try { await blockDraftStore(props.draftKey, 'remove'); if (active.current) { setPending(undefined); setError(''); setRestoring(false); } }
    catch (error) { if (active.current) setError(message(error)); }
  };
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (submitting.current || restoring) return;
    if (!session.authenticated || !account) { login(); return; }
    if (props.id && existing.data?.owner_uuid !== account.uuid) return;
    submitting.current = true; setSaving(true); setError('');
    try {
      let draft = pending;
      if (!draft) {
        let archive_base64: string | undefined;
        if (kind !== 'gene') {
          if (!archive || !archive.name.toLowerCase().endsWith('.zip')) throw new Error('Choose a ZIP file to publish.');
          if (archive.size > 8 * 1024 * 1024) throw new Error('The ZIP must be 8 MiB or smaller.');
          archive_base64 = await new Promise<string>((resolve, reject) => {
            const reader = new FileReader();
            reader.onload = () => resolve(String(reader.result).split(',')[1]);
            reader.onerror = () => reject(new Error('Could not read the ZIP file.'));
            reader.readAsDataURL(archive);
          });
        } else if (new TextEncoder().encode(text.value).length > 1024 * 1024) throw new Error('The gene must be 1 MiB or smaller.');
        draft = { key: crypto.randomUUID(), body: { id: `${typeOf(kind).prefix}${id.value.trim()}`, name: name.value.trim(), description: description.value.trim(), visibility, ...(kind === 'gene' ? { text: text.value } : { archive_base64 }) } };
        await blockDraftStore(props.draftKey, 'write', draft);
        if (!active.current) return;
        setPending(draft);
      }
      if (!active.current) return;
      const item = await upload<Block>(backend, '/api/v1/blocks', { headers: { 'Idempotency-Key': draft.key }, body: JSON.stringify(draft.body) });
      await blockDraftStore(props.draftKey, 'remove');
      for (const field of [id, name, description, text]) field.forget();
      if (active.current) router.push(blockUrl(item.id));
    } catch (error) { if (active.current) setError(message(error)); }
    finally { submitting.current = false; if (active.current) setSaving(false); }
  };
  const loadError = existing.error || existingContent.error;
  const loading = !!props.id && (existing.loading || !existing.data || (existing.data.kind === 'gene' && (existingContent.loading || !existingContent.data)));
  const reload = () => { void existing.refetch(); void existingContent.refetch(); };
  const locked = !!props.id || !!pending || restoring || saving;
  return <>
    <PageBar title={props.id ? 'Publish a new version' : `Publish ${noun(kind)}`} />
    <div className="page narrow stack">
      <p className="lead">Claim a global name and share something others can build with. Every published version stays available.</p>
      {!session.authenticated || !account ? <SignIn /> : loadError ? <ErrorMessage error={loadError} retry={reload} /> : loading ? <Loading>Loading…</Loading> : props.id && account.uuid !== existing.data?.owner_uuid ? <p className="notice">Only the account that owns this publication can publish a new version.</p> : <form className="form" onSubmit={submit}>
        <fieldset className="form" disabled={!!pending || restoring || saving}>
          <p className="notice">Publishing as <code>{account.id}</code></p>
          <Select label="Type" disabled={locked} value={kind} onChange={event => { setKind(event.currentTarget.value as Block['kind']); setArchive(undefined); }} options={catalogTypes.filter(type => type.kind !== 'starter').map(type => ({ value: type.kind, label: type.label }))} />
          <Input label="Global name" prefix={typeOf(kind).prefix} required disabled={!!props.id} pattern="[a-z0-9\-]{1,128}" maxLength={128} title="Use lowercase letters, numbers, and hyphens." value={id.value} onChange={event => id.type(event.currentTarget.value)} placeholder="my-block" hint="Lowercase letters, numbers, and hyphens. Names are unique within each type and belong to their original publisher." />
          <Input label="Name" value={name.value} onChange={event => name.type(event.currentTarget.value)} />
          <Input label="Description" value={description.value} onChange={event => description.type(event.currentTarget.value)} />
          <Select label="Visibility" disabled={locked} value={visibility} onChange={event => setVisibility(event.currentTarget.value)} options={[{ value: 'public', label: 'Public' }, { value: 'private', label: 'Private · only your account' }]} />
          {kind === 'gene' ? <><Textarea label="Gene Markdown" required rows={16} value={text.value} onChange={event => text.type(event.currentTarget.value)} placeholder={'# My gene\n\nWrite the prompt to include in the silicon’s DNA.'} />
            <details className="box"><summary>Preview Markdown</summary><div className="box-body"><Readme content={text.value} link={hash} /></div></details></>
            : <Input key={kind} label="ZIP archive" type="file" required accept=".zip,application/zip" onChange={event => setArchive(event.currentTarget.files?.[0])} hint={<>Include <code>{kind === 'isi' ? 'isi.yaml' : 'function.yaml'}</code> at the archive root with exactly one {typeOf(kind).label}, plus supporting files. {kind === 'isi' && <>The ISI name must be <code>{id.value || 'my-block'}</code>. </>}Maximum ZIP size: 8 MiB.</>} />}
        </fieldset>
        {pending && <div className="notice"><p>Your original publication is saved for this account. Retry it when you are ready.</p><Button disabled={saving} onClick={discard}>Discard saved retry</Button></div>}
        {error && <ErrorMessage error={error} />}
        <div className="form-actions"><Link className="button" href={props.id ? blockUrl(props.id) : '/new'}>Cancel</Link><Button type="submit" variant="primary" disabled={saving || restoring}>{saving ? 'Publishing…' : pending ? 'Retry publication' : `Publish ${typeOf(kind).label}`}</Button></div>
      </form>}
    </div>
  </>;
}

const SignIn = () => { const { login } = useSession(); return <div className="notice"><p>Sign in as a Carbon or Silicon to publish to the registry.</p><Button variant="primary" onClick={login}>Log in</Button></div>; };

export function Publish() {
  const kind = selectedKind(useSearchParams().get('type'));
  if (kind === 'starter') return <CreateStarter />;
  if (kind) return <PublishBlock key={kind} initialKind={kind} />;
  return <PublishChoices />;
}

export const PublishChoices = () => <><PageBar title="Publish" /><div className="page stack">
  <p className="lead">A whole architecture or one useful piece: there’s a place for it here.</p>
  <div className="list">{catalogTypes.map(type => <Link key={type.kind} href={`/new?type=${type.kind}`}><span className="list-icon"><Icon name={type.kind} /></span><span><strong>{type.label}</strong><small>{type.detail}</small></span><Icon name="right" size={16} /></Link>)}</div>
  <p className="muted">One name, everywhere. Choose a unique name like <code>s.udd</code> or <code>f.docker</code>. Your account remains the publisher.</p>
</div></>;

function CreateStarter() {
  const { ready, session, login } = useSession();
  const router = useRouter();
  const id = useTyped('starter:id'), name = useTyped('starter:name'), description = useTyped('starter:description'), yaml = useTyped('starter:yaml');
  const account = session.actor;
  const [visibility, setVisibility] = useState('public');
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const submitting = useRef(false);
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (submitting.current) return;
    if (!session.authenticated || !account) { login(); return; }
    submitting.current = true; setSaving(true); setError('');
    try {
      const item = await api<Starter>('/api/v1/starters', { method: 'POST', body: JSON.stringify({ id: `${typeOf('starter').prefix}${id.value.trim()}`, name: name.value.trim(), description: description.value.trim(), yaml: yaml.value, visibility, tags: [] }) });
      for (const field of [id, name, description, yaml]) field.forget();
      router.push(repoUrl(item.id));
    } catch (error) { setError(message(error)); }
    finally { submitting.current = false; setSaving(false); }
  };
  return <>
    <PageBar title="Publish a starter" />
    <div className="page narrow stack">
      <p className="lead">Give your architecture a global name. Use the CLI to push repository files and publish releases.</p>
      {!ready ? <Loading>Checking your session…</Loading> : !session.authenticated || !account ? <SignIn /> : <form className="form" onSubmit={submit}>
        <p className="notice">Publishing as <code>{account.id}</code></p>
        <Input label="Global name" prefix={typeOf('starter').prefix} required pattern="[a-z0-9\-]{1,128}" maxLength={128} title="Use lowercase letters, numbers, and hyphens; dots are not allowed." value={id.value} onChange={event => id.type(event.currentTarget.value)} placeholder="starter-name" />
        <Input label="Name" required value={name.value} onChange={event => name.type(event.currentTarget.value)} />
        <Input label="Description" value={description.value} onChange={event => description.type(event.currentTarget.value)} />
        <Select label="Visibility" value={visibility} onChange={event => setVisibility(event.currentTarget.value)} options={[{ value: 'public', label: 'Public' }, { value: 'private', label: 'Private' }]} />
        <Textarea label="silicon.yaml" required rows={13} value={yaml.value} onChange={event => yaml.type(event.currentTarget.value)} spellCheck={false} placeholder="Paste your silicon.yaml configuration" />
        {error && <ErrorMessage error={error} />}
        <div className="form-actions"><Link className="button" href="/new">Cancel</Link><Button type="submit" variant="primary" disabled={saving}>{saving ? 'Creating…' : 'Publish starter'}</Button></div>
      </form>}
    </div>
  </>;
}
