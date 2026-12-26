'use client';

import { useEffect, type ReactNode } from 'react';
import Link from 'next/link';
import { usePathname, useRouter } from 'next/navigation';
import type { Actor } from './api';
import { catalogTypes, kindUrl } from './catalog';
import { github } from './links';
import { useSession } from './session';
import { ErrorMessage } from './shared';
import { Button, Glyph, Icon, type IconName } from './ui';

const Avatar = ({ actor }: { actor: Actor }) => <span className="avatar" aria-hidden="true">{actor.pfp_url ? <img src={actor.pfp_url} alt="" /> : (actor.display_name || actor.id.split(':')[1]).slice(0, 1).toUpperCase()}</span>;

function Account() {
  const { session, ready, checking, busy, contexts, login, logout, retry, selectContext } = useSession();
  const actor = session.actor;
  useEffect(() => {
    const click = (event: MouseEvent) => {
      const menu = document.querySelector<HTMLDetailsElement>('.account[open]');
      if (menu && !menu.contains(event.target as Node)) menu.open = false;
    };
    document.addEventListener('click', click);
    return () => document.removeEventListener('click', click);
  }, []);
  if (!ready) return checking ? <div className="account-row" role="status"><span className="avatar" /><span className="muted">Checking session…</span></div> : <Button onClick={retry}>Retry session</Button>;
  if (!session.authenticated || !actor) return <Button variant="primary" disabled={busy} onClick={login}>Log in</Button>;
  const accounts = contexts.length ? contexts : [{ context_id: session.context_id!, actor, selected: true }];
  // Close the menu and hand focus back to it first, so the login dialog returns focus there too.
  const choose = (action: () => void) => (event: React.MouseEvent<HTMLElement>) => {
    const menu = event.currentTarget.closest('details')!;
    menu.open = false; menu.querySelector('summary')?.focus();
    action();
  };
  return <details className="account" onKeyDown={event => { if (event.key === 'Escape') { event.currentTarget.open = false; event.currentTarget.querySelector('summary')?.focus(); } }}>
    <summary className="account-row" aria-label={`Account: ${actor.display_name || actor.id}`}><Avatar actor={actor} /><span className="account-name">{actor.display_name || actor.id}</span><Icon name="updown" size={16} /></summary>
    <div className="menu">
      {accounts.map(context => <button key={context.context_id} type="button" disabled={busy} aria-current={context.context_id === session.context_id || undefined} onClick={choose(() => selectContext(context.context_id))}><Avatar actor={context.actor} /><code>{context.actor.id}</code>{context.context_id === session.context_id && <Icon name="check" size={16} />}</button>)}
      <hr />
      <button type="button" disabled={busy} onClick={choose(login)}>Add account</button>
      <button type="button" disabled={busy} onClick={choose(logout)}>Sign out</button>
    </div>
  </details>;
}

/** The other sites' addresses come from the server, which reads them from its settings. */
export function Shell({ apps, accounts, children }: { apps: string; accounts?: string; children: ReactNode }) {
  const path = usePathname();
  const router = useRouter();
  const { error, retry, popupPending, cancelPopup } = useSession();
  const search = () => {
    const input = document.querySelector<HTMLInputElement>('#search');
    if (input) input.focus(); else router.push('/explore#search');
  };
  useEffect(() => {
    const keyboard = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') { event.preventDefault(); search(); }
    };
    window.addEventListener('keydown', keyboard);
    return () => window.removeEventListener('keydown', keyboard);
  });
  const item = (href: string, icon: IconName, label: string) => <Link key={href} href={href} aria-current={path === href || (href === '/explore' && path === '/') ? 'page' : undefined}><Icon name={icon} />{label}</Link>;
  return <div className="shell">
    <a className="skip-link" href="#main-content">Skip to content</a>
    <aside className="sidebar">
      <Link className="brand" href="/explore"><Glyph /><span>Team of Silicons <b>Starter</b></span></Link>
      <button type="button" className="search-row" onClick={search} aria-label="Search the registry"><Icon name="search" size={16} /><span>Search</span><kbd>⌘K</kbd></button>
      <nav className="nav" aria-label="Main navigation">
        {item('/explore', 'all', 'Explore')}
        <div className="nav-types">{catalogTypes.map(type => item(kindUrl(type.kind), type.kind, type.plural))}</div>
        <div className="nav-more">{item('/new', 'plus', 'Publish')}{item('/docs', 'book', 'Documentation')}</div>
      </nav>
      <div className="sidebar-account"><Account /></div>
      <div className="sidebar-links"><a className="chip" href={github}>GitHub</a><a className="chip" href={apps}>Apps</a>{accounts && <a className="chip" href={accounts}>Accounts</a>}</div>
    </aside>
    <main id="main-content" className="panel" tabIndex={-1}>
      {popupPending && <div className="notice banner" role="status"><p>Complete sign-in in the Silicon Accounts window.</p><Button onClick={cancelPopup}>Cancel sign-in</Button></div>}
      {error && <div className="banner"><ErrorMessage error={error} retry={retry} /></div>}
      {children}
    </main>
    <div className="frame" aria-hidden="true" />
  </div>;
}
