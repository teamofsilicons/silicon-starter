'use client';

import { createContext, Fragment, useContext, useMemo, useState, type FormEvent, type ReactNode } from 'react';
import Link from 'next/link';
import { useParams } from 'next/navigation';
import { api, message } from './client';
import { Command, CopyButton } from './copy-button';
import { isReadme, ownerUrl, repoUrl, sizeLabel } from './links';
import { PixelMark } from './pixel-mark';
import { Readme } from './readme';
import { useSession } from './session';
import { Ago, downloadFile, ErrorMessage, Loading, useResource, type Discussion, type Repository, type RepoFile, type Starter, type Version } from './shared';
import { useTyped } from './typed';
import { Badge, Button, Icon, PageBar, Textarea, type IconName } from './ui';

export type RepositoryInitial = { starter?: Starter; repository?: Repository; versions?: Version[] };
type Loaded = { base: string; item: Starter; repository: ReturnType<typeof useResource<Repository>>; versions: ReturnType<typeof useResource<Version[]>>; releases: Version[]; archive: (ref?: string) => void };
const Context = createContext<Loaded | null>(null);

/** Everything the sections of one starter share. It stays mounted while you move between files and tabs. */
export function RepositoryShell({ id, initial, children }: { id: string; initial: RepositoryInitial; children: ReactNode }) {
  const { ready, session, login } = useSession();
  const section = useParams<{ path?: string[] }>().path?.[0] || 'code';
  const tab = ['tree', 'blob'].includes(section) ? 'code' : section;
  const base = `/api/v1/starters/${encodeURIComponent(id)}`;
  const starter = useResource<Starter>(base, initial.starter);
  const repository = useResource<Repository>(`${base}/files`, initial.repository);
  const versions = useResource<Version[]>(`${base}/versions`, initial.versions);
  const releases = useMemo(() => [...(versions.data || [])].sort((a, b) => +new Date(b.published_at) - +new Date(a.published_at)), [versions.data]);
  const [error, setError] = useState('');
  const [starred, setStarred] = useState(false);
  const item = starter.data;
  const archive = async (ref?: string) => {
    try {
      setError('');
      const payload = await api<{ bundle_base64: string }>(`${base}/archive${ref ? `?ref=${encodeURIComponent(ref)}` : ''}`);
      downloadFile(Uint8Array.from(atob(payload.bundle_base64), character => character.charCodeAt(0)), `${item?.id || id}.bundle`, 'application/octet-stream');
    } catch (error) { setError(message(error)); }
  };
  const star = async () => {
    if (!session.authenticated) { login(); return; }
    try { setError(''); starter.mutate(await api<Starter>(`${base}/star`, { method: 'POST' })); setStarred(true); }
    catch (error) { setError(message(error)); }
  };
  if (starter.error || !item) return <><PageBar title={id} /><div className="page">{starter.error ? <ErrorMessage error={starter.error} retry={starter.refetch} /> : <Loading>Loading starter…</Loading>}</div></>;
  const tabs: [string, string, IconName][] = [['code', 'Code', 'function'], ...(repository.data?.files.some(file => file.path === '.starterbase/starter.yaml') ? [['template', 'Template', 'template'] as [string, string, IconName]] : []), ['architecture', 'Architecture', 'starter'], ['releases', 'Releases', 'releases'], ['discussions', 'Discussions', 'discussions']];
  return <Context value={{ base, item, repository, versions, releases, archive }}>
    <PageBar title={<Link href={repoUrl(item.id)}>{item.id}</Link>}>
      <Button disabled={!ready} onClick={star}><Icon name="star" size={16} />{starred ? 'Starred' : 'Star'} <span className="muted">{item.stars}</span></Button>
      <Button variant="primary" onClick={() => archive()}><Icon name="download" size={16} />Download <span className="wide-only">bundle</span></Button>
    </PageBar>
    <div className="page stack">
      <section className="summary"><PixelMark id={item.id} /><div>
        <p className="lead">{item.description || (item.name !== item.id && item.name) || 'A complete starting point for a Silicon.'}</p>
        <p className="meta">{item.visibility === 'private' && <Badge>Private</Badge>}<Link href={ownerUrl(item.owner)}><code>{item.owner}</code></Link><span>{item.downloads.toLocaleString('en-US')} downloads</span>{releases[0] && <Link href={repoUrl(item.id, 'releases')}>v{releases[0].version}</Link>}<span>Updated <Ago date={item.updated_at} /></span></p>
        {item.tags.length > 0 && <div className="tags">{item.tags.map(tag => <Link className="chip" key={tag} href={`/explore?q=${encodeURIComponent(tag)}`}>{tag}</Link>)}</div>}
      </div></section>
      <Command>{`starter download ${item.id}`}</Command>
      {error && <ErrorMessage error={error} />}
      <nav className="tabs" aria-label="Starter sections">{tabs.map(([name, label, icon]) => <Link key={name} href={repoUrl(item.id, name)} aria-current={tab === name ? 'page' : undefined}><Icon name={icon} size={16} />{label}{name === 'releases' && releases.length > 0 && <span>{releases.length}</span>}</Link>)}</nav>
      {children}
    </div>
  </Context>;
}

/** `content` is the server's copy of the one file this page shows. */
export function RepositorySection({ section, path, content }: { section: string; path: string; content?: string | null }) {
  const loaded = useContext(Context);
  if (!loaded) return null;
  if (section === 'code' || section === 'tree' || section === 'blob') return <Code {...loaded} blob={section === 'blob'} path={path} content={content} />;
  if (section === 'template') return <Template {...loaded} />;
  if (section === 'architecture') return <Architecture yaml={loaded.item.yaml} />;
  if (section === 'releases') return <Releases {...loaded} />;
  if (section === 'discussions') return <Discussions base={loaded.base} />;
  return <Missing item={loaded.item}>Page not found</Missing>;
}

const Missing = ({ item, children }: { item: Starter; children: string }) => <div className="empty"><h2>{children}</h2><Link className="button" href={repoUrl(item.id)}>Show all files</Link></div>;

const reasons: Record<string, string> = {
  binary: 'This is a binary file.', large: 'This file is too large to preview.', response_limit: 'The repository preview reached its size limit.', symlink: 'This is a symbolic link.', submodule: 'This is a Git submodule.',
};

function Code({ item, repository, blob, path, content }: Loaded & { blob: boolean; path: string; content?: string | null }) {
  const [filter, setFilter] = useState('');
  if (repository.error) return <ErrorMessage error={repository.error} retry={repository.refetch} />;
  if (!repository.data) return <Loading>Reading repository files…</Loading>;
  const files = repository.data.files, parts = path.split('/').filter(Boolean);
  const prefix = path && !blob ? `${path}/` : '';
  const directory = new Map<string, { name: string; path: string; file?: RepoFile }>();
  for (const file of files) {
    if (!file.path.startsWith(prefix)) continue;
    const [name, ...rest] = file.path.slice(prefix.length).split('/');
    if (name) directory.set(name, { name, path: prefix + name, file: rest.length ? undefined : file });
  }
  const entries = [...directory.values()].filter(entry => entry.name.toLowerCase().includes(filter.toLowerCase())).sort((a, b) => Number(!!a.file) - Number(!!b.file) || a.name.localeCompare(b.name));
  const shown = files.find(file => blob ? file.path === path : isReadme(file.path, path));
  const text = shown?.content ?? content ?? null;
  const readmeLink = (target: string) => {
    if (target.startsWith('#')) return target;
    let normalized = new URL(target, `https://repository.invalid/${prefix}`).pathname.slice(1);
    try { normalized = decodeURIComponent(normalized); } catch { /* a stray % is part of the name */ }
    return repoUrl(item.id, files.some(file => file.path === normalized) ? 'blob' : 'tree', normalized);
  };
  return <>
    {repository.data.truncated && <p className="notice">This repository is too large to preview completely. Download the Git bundle for all files.</p>}
    {path && <nav className="crumbs" aria-label="File path"><Link href={repoUrl(item.id)}>{item.id}</Link>{parts.map((part, index) => <Fragment key={index}><span>/</span>{index < parts.length - 1 ? <Link href={repoUrl(item.id, 'tree', parts.slice(0, index + 1).join('/'))}>{part}</Link> : <strong>{part}</strong>}</Fragment>)}</nav>}
    {blob ? !shown ? <Missing item={item}>File not found</Missing> : <section className="box">
      <header><h2>{parts.at(-1)}</h2><span className="muted">{sizeLabel(shown)}{text !== null && ` · ${text.split('\n').length} lines`}</span>{text !== null && <CopyButton text={text} label="Copy file" />}</header>
      {text !== null ? <pre className="source">{text.split('\n').map((line, index) => <div key={index} id={`L${index + 1}`}><a href={`#L${index + 1}`} aria-label={`Line ${index + 1}`}>{index + 1}</a><code>{line || '\n'}</code></div>)}</pre> : <div className="empty"><h2>No preview</h2><p>{reasons[shown.reason || ''] || 'This file cannot be shown as text.'} Download the Git bundle to open it.</p></div>}
    </section> : prefix && !directory.size ? <Missing item={item}>Folder not found</Missing> : <>
      <section className="box"><header><h2>{repository.data.draft ? 'Account draft' : 'Files'}</h2>{repository.data.commit && <code className="muted" title={repository.data.commit}>{repository.data.commit.slice(0, 10)}</code>}
        {files.length > 12 && <label className="search small"><span className="sr-only">Filter this folder</span><Icon name="search" size={14} /><input type="search" placeholder="Filter this folder…" value={filter} onChange={event => setFilter(event.currentTarget.value)} /></label>}</header>
        <div className="rows">
          {prefix && <Link href={repoUrl(item.id, parts.length > 1 ? 'tree' : 'code', parts.slice(0, -1).join('/'))}><Icon name="folder" size={16} /><span>..</span></Link>}
          {entries.map(entry => <Link key={entry.path} href={repoUrl(item.id, entry.file ? 'blob' : 'tree', entry.path)}><Icon name={entry.file ? 'file' : 'folder'} size={16} /><span>{entry.name}</span>{entry.file && <small>{sizeLabel(entry.file)}</small>}</Link>)}
          {!entries.length && <p>{filter ? 'No files match this filter.' : 'No source files are available.'}</p>}
        </div></section>
      {shown && text !== null && <section className="box"><header><h2><Link href={repoUrl(item.id, 'blob', shown.path)}>{shown.path.split('/').pop()}</Link></h2></header><div className="box-body"><Readme content={text} link={readmeLink} /></div></section>}
    </>}
  </>;
}

function Architecture({ yaml }: { yaml: string }) {
  const sections: { name: string; body: string }[] = [];
  for (const line of yaml.split('\n')) {
    const section = /^(silicon|isi|access|flow):/.exec(line);
    if (section || !sections.length) sections.push({ name: section?.[1] || 'configuration', body: line });
    else sections[sections.length - 1].body += `\n${line}`;
  }
  const blocks = sections.filter(block => block.body.trim());
  return blocks.length ? blocks.map((block, index) => <section key={index} className="box"><header><h2>{block.name}</h2>{index === 0 && <CopyButton text={yaml} label="Copy the whole configuration" />}</header><pre><code>{block.body}</code></pre></section>) : <div className="empty"><h2>No architecture configuration</h2></div>;
}

function Releases({ versions, releases, archive }: Loaded) {
  if (versions.error) return <ErrorMessage error={versions.error} retry={versions.refetch} />;
  if (versions.loading) return <Loading>Loading releases…</Loading>;
  if (!releases.length) return <div className="empty"><h2>No releases yet</h2><p>The owner can publish the first version with the CLI.</p></div>;
  return releases.map((version, index) => <section key={version.version} className="box"><header><h2>v{version.version}</h2>{index === 0 && <Badge>Latest</Badge>}<span className="muted"><span className="wide-only"><code title={version.commit}>{version.commit.slice(0, 10)}</code> · </span><Ago date={version.published_at} /></span><Button onClick={() => archive(version.version)}><Icon name="download" size={16} />Download</Button></header><p className="box-body">{version.notes || 'No release notes provided.'}</p></section>);
}

function CommentThread({ item, all, ancestors = [] }: { item: Discussion; all: Discussion[]; ancestors?: string[] }) {
  const branch = [...ancestors, item.id];
  return <article className="comment">
    <header><span className="avatar" aria-hidden="true">{item.author.split(':').pop()!.slice(0, 1).toUpperCase()}</span><strong>{item.author}</strong><span className="muted"><Ago date={item.created_at} /></span></header>
    <p>{item.body}</p>
    {all.filter(child => child.parent_id === item.id && !branch.includes(child.id)).map(child => <CommentThread key={child.id} item={child} all={all} ancestors={branch} />)}
  </article>;
}

function Discussions({ base }: { base: string }) {
  const { session, login } = useSession();
  const discussions = useResource<Discussion[]>(`${base}/discussions`);
  const comment = useTyped(`comment:${base}`);
  const [posting, setPosting] = useState(false);
  const [error, setError] = useState('');
  const threads = discussions.data?.filter(comment => !comment.parent_id) || [];
  const post = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!comment.value.trim() || posting) return;
    setPosting(true); setError('');
    try { await api(`${base}/discussions`, { method: 'POST', body: JSON.stringify({ body: comment.value.trim() }) }); comment.fill(''); comment.forget(); await discussions.refetch(); }
    catch (error) { setError(message(error)); }
    finally { setPosting(false); }
  };
  return <>
    {discussions.error ? <ErrorMessage error={discussions.error} retry={discussions.refetch} /> : !discussions.data ? <Loading>Loading discussions…</Loading> : threads.length ? <section className="box comments">{threads.map(comment => <CommentThread key={comment.id} item={comment} all={discussions.data!} />)}</section> : <div className="empty"><h2>Start a conversation</h2><p>Ask the author something, or tell them what you made.</p></div>}
    {error && <ErrorMessage error={error} />}
    {session.authenticated ? <form className="form" onSubmit={post}><Textarea label="Add a comment" required rows={4} value={comment.value} onChange={event => comment.type(event.currentTarget.value)} placeholder="Leave a note for the author…" /><div className="form-actions"><Button type="submit" variant="primary" disabled={posting || !comment.value.trim()}>{posting ? 'Posting…' : 'Post comment'}</Button></div></form> : <div><Button onClick={login}>Log in to join the discussion</Button></div>}
  </>;
}

function Template({ item, repository }: Loaded) {
  if (repository.error) return <ErrorMessage error={repository.error} retry={repository.refetch} />;
  if (!repository.data) return <Loading>Reading template…</Loading>;
  const { files, template: recipe, template_error: problem, truncated } = repository.data;
  const ingredients = files.filter(file => file.path.startsWith('.starterbase/'));
  const source = (path = '') => repoUrl(item.id, path ? 'blob' : 'tree', `.starterbase${path && `/${path}`}`);
  const value = (value: unknown) => typeof value === 'string' && value ? value : JSON.stringify(value, null, 2);
  if (!ingredients.some(file => file.path === '.starterbase/starter.yaml')) return <div className="empty"><h2>No template recipe</h2><p>{truncated ? 'The repository preview is incomplete. Download the Git bundle to check for a recipe.' : 'This starter uses its files directly, without a .starterbase/starter.yaml recipe.'}</p></div>;
  const step = (number: number, title: string, about: ReactNode, body?: ReactNode) => <li className="box"><header><span className="avatar">{number}</span><h2>{title}</h2></header><div className="box-body"><p>{about}</p>{body}</div></li>;
  return <>
    <p className="notice">{recipe?.description || 'Questions, build steps, and source ingredients for this starter.'} Expressions and scripts run on your computer, through the CLI.<Link className="button" href={source('starter.yaml')}>View starter.yaml</Link></p>
    {problem ? <ErrorMessage error={`Template preview unavailable: ${problem}`} /> : !recipe && <p className="notice">Template metadata is unavailable. Browse the source ingredients below.</p>}
    {recipe && <ol className="steps">
      {step(1, 'Choose a folder', 'Starter asks for an available destination folder unless you supply one. Your folder name is separate from the silicon’s identity.')}
      {step(2, 'Resolve answers in order', 'Press Enter to accept a resolved default. Saved answers are reused on updates; variables without a prompt resolve silently.', recipe.variables.length ? <ol className="questions">{recipe.variables.map(variable => <li key={variable.name}>
        <p><code>{variable.name}</code> <Badge>{variable.type}</Badge>{!variable.prompt && <span className="muted"> No question · resolves silently</span>}</p>
        {variable.prompt && <h3>{variable.prompt}</h3>}
        <dl>{variable.when && <><dt>Active when</dt><dd><pre>{variable.when}</pre></dd></>}{variable.choices != null && <><dt>Choices</dt><dd><pre>{value(variable.choices)}</pre></dd></>}<dt>Default</dt><dd><pre>{value(variable.default)}</pre></dd></dl>
        {variable.type === 'secret' && <p className="muted">Input is masked in the terminal. The answer is saved locally and available to templates and scripts.</p>}
      </li>)}</ol> : <p className="muted">This template has no variables.</p>)}
      {step(3, 'Render files', 'Templates use the active answers. Other declared files copy unchanged into a fresh build directory.', recipe.files.length ? <ul className="mapping">{recipe.files.map((file, index) => <li key={index}><Link href={source(file.from)}><code>{file.from}</code></Link><span aria-label="produces">→</span><code>{file.to}</code></li>)}</ul> : <p className="muted">No declared files; build scripts may create outputs.</p>)}
      {step(4, 'Run build steps', <>Commands run in the recipe directory after rendering. Script output in <code>STARTER_OUTPUT</code> is included in the build.</>, recipe.build.length ? recipe.build.map((command, index) => <pre key={index}>{command}</pre>) : <p className="muted">No build commands.</p>)}
      {step(5, 'Validate and apply', 'Starter validates the generated configuration and merges it with local edits. Answers and the generated baseline are saved after the complete build succeeds. An unresolved update leaves live files intact.')}
    </ol>}
    <section className="box"><header><h2>Source ingredients</h2><Link className="button" href={source()}>Browse</Link></header>
      {truncated && <p className="notice">This preview is incomplete. Download the Git bundle to see all source ingredients.</p>}
      <div className="rows">{ingredients.map(file => <Link key={file.path} href={repoUrl(item.id, 'blob', file.path)}><Icon name="file" size={16} /><span>{file.path.slice('.starterbase/'.length)}</span><small>{sizeLabel(file)}</small></Link>)}</div></section>
  </>;
}
