import Link from 'next/link';
import { catalogKind, catalogTypes } from './catalog';
import { blockUrl, ownerUrl, repoUrl } from './links';
import { PixelMark } from './pixel-mark';
import type { Block, Starter } from './shared';
import { Badge, Icon } from './ui';

export function Card({ item }: { item: Starter | Block }) {
  const type = catalogTypes.find(type => type.kind === catalogKind(item))!;
  return <article className="card">
    <PixelMark id={item.id} />
    <div className="card-body">
      <h2><Link href={'kind' in item ? blockUrl(item.id) : repoUrl(item.id)}>{item.id}</Link>{item.visibility === 'private' && <Badge>Private</Badge>}</h2>
      <p>{item.description || (item.name !== item.id && item.name) || type.label}</p>
      {'tags' in item && item.tags.length > 0 && <div className="tags">{item.tags.map(tag => <Link className="chip" key={tag} href={`/explore?q=${encodeURIComponent(tag)}`}>{tag}</Link>)}</div>}
      <footer><Link href={ownerUrl(item.owner)}><code>{item.owner}</code></Link>
        <span title="Downloads"><Icon name="download" size={14} />{item.downloads.toLocaleString('en-US')}</span>
        {'stars' in item && <span title="Stars"><Icon name="star" size={14} />{item.stars.toLocaleString('en-US')}</span>}</footer>
    </div>
  </article>;
}
