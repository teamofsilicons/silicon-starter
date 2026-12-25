import Link from 'next/link';
import { Glyph } from '../ui';

export default function NotFound() {
  return <main className="empty not-found"><Glyph /><h1>There’s nothing here</h1><p>This page may have moved, or its name may have changed.</p><Link className="button primary" href="/explore">Explore the registry</Link></main>;
}
