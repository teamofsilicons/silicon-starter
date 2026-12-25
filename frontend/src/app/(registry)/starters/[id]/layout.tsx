import type { Metadata } from 'next';
import { withoutContents } from '../../../../links';
import { RepositoryShell } from '../../../../repository-page';
import { load } from '../../../../server';
import type { Repository, Starter, Version } from '../../../../shared';

type Props = { params: Promise<{ id: string }>; children: React.ReactNode };

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const { id } = await params;
  const starter = await load<Starter>(`starters/${id}`);
  return { title: decodeURIComponent(id), description: starter?.description || `A starter for a new Silicon, published by ${starter?.owner || 'the community'}.` };
}
export default async function StarterLayout({ params, children }: Props) {
  const { id } = await params;
  const [starter, repository, versions] = await Promise.all([load<Starter>(`starters/${id}`), load<Repository>(`starters/${id}/files`), load<Version[]>(`starters/${id}/versions`)]);
  return <RepositoryShell key={id} id={decodeURIComponent(id)} initial={{ starter, repository: withoutContents(repository), versions }}>{children}</RepositoryShell>;
}
