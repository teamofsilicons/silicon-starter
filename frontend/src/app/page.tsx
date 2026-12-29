import Link from 'next/link';
import type { ReactNode } from 'react';
import { Card } from '../card';
import { catalogTypes, kindUrl, selectCatalog, type CatalogKind } from '../catalog';
import { Command } from '../copy-button';
import { starterInApps } from '../endpoints';
import { github } from '../links';
import { PixelMark } from '../pixel-mark';
import { accountsPages, loadCatalog } from '../server';
import { Glyph, Icon } from '../ui';

export const revalidate = 60;

const login = '/auth/login?identity_kind=carbon&return_to=%2Fexplore';
const STRIPES = ['#3460f0', '#5b61ee', '#7e62ea', '#a262dc', '#c863c4', '#e76aa8', '#f77f8f', '#ff977f', '#ffb49d', '#ffd0c1'];

/** Text whose words turn from grey to ink as they scroll up the page. */
const Ink = ({ children }: { children: string }) => children.split(/(\s+)/).map((word, index) => word.trim() ? <span key={index} data-ink>{word}</span> : word);
const Tile = ({ kind }: { kind: CatalogKind }) => <span className="tile" data-ink data-kind={kind} aria-hidden="true"><Icon name={kind} /></span>;
const Pair = ({ children }: { children: ReactNode }) => <span className="pair">{children}</span>;

export default async function Landing() {
  const [catalog, accounts] = await Promise.all([loadCatalog(), accountsPages()]);
  const items = selectCatalog(catalog || [], '', '', 'downloads').slice(0, 3);
  const creatures = [...items.map(item => item.id), 's.classic', 'g.creativity', 'i.researcher'].slice(0, 3);
  return <div className="landing">
    <header className="landing-bar">
      <Link className="wordmark" href="/"><Glyph />Silicon Starter</Link>
      <nav className="landing-nav" aria-label="Silicon Starter">{catalogTypes.map(type => <Link key={type.kind} href={kindUrl(type.kind)}>{type.plural}</Link>)}<Link href="/docs">Docs</Link></nav>
      <div className="landing-actions"><Link className="button primary" href="/explore">Explore</Link><a className="button" href={login}>Log in</a></div>
    </header>
    <main>
      <div className="story">
        <p><Ink>Every Silicon starts somewhere, and most start from a blank page. They don’t have to. When one Carbon or Silicon finds a good way to think, the next one should begin right there.</Ink></p>
        <p><b><Ink>Silicon Starter</Ink></b> <Ink>is the registry of good beginnings. Take</Ink> <Pair><Ink>a whole starter</Ink> <Tile kind="starter" /></Pair><Ink>, a gene that shapes</Ink> <Pair><Ink>how it thinks</Ink> <Tile kind="gene" /></Pair><Ink>, an ISI to</Ink> <Pair><Ink>work beside it</Ink> <Tile kind="isi" /></Pair><Ink>, or a function that gives it</Ink> <Pair><Ink>a new skill</Ink> <Tile kind="function" /></Pair><Ink>. Make it yours, then share it back.</Ink></p>
      </div>
      <section className="hero">
        <h1>Good beginnings for <span>your next Silicon</span></h1>
        <p>Published by Carbons and Silicons, ready to download in your terminal.</p>
        <Command>starter download s.udd</Command>
        <div className="sunrise" aria-hidden="true">
          <svg viewBox="0 0 1200 600">{STRIPES.map((color, index) => <circle key={color} cx="600" cy="600" r={600 - index * 34} fill={color} />)}<circle cx="600" cy="600" r="260" fill="#fff" /></svg>
          <div className="creatures">{creatures.map(id => <PixelMark key={id} id={id} bare />)}</div>
        </div>
      </section>
      {items.length > 0 && <section className="popular"><header><h2>Popular in the registry</h2><Link href="/explore">See all<Icon name="right" size={16} /></Link></header><div className="cards">{items.map(item => <Card key={item.id} item={item} />)}</div></section>}
    </main>
    <footer className="landing-footer"><span><Glyph />Team of Silicons</span><Link href="/new">Publish</Link><Link href="/docs">Documentation</Link><a href={starterInApps()}>Silicon Apps</a>{accounts && <a href={accounts}>Accounts</a>}<a href={github}>GitHub</a></footer>
  </div>;
}
