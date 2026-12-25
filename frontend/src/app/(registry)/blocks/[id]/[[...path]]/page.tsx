import type { Metadata } from 'next';
import { notFound } from 'next/navigation';
import { BlockPage, PublishBlock, type BlockInitial } from '../../../../../block-pages';
import { load } from '../../../../../server';
import type { Block, BlockContent } from '../../../../../shared';

type Props = { params: Promise<{ id: string; path?: string[] }> };
export const revalidate = 60;
export const generateStaticParams = () => [];

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const { id } = await params;
  if (id === 'new') return { title: 'Publish' };
  const block = await load<Block>(`blocks/${id}`);
  return { title: decodeURIComponent(id), ...(block?.description && { description: block.description }) };
}
export default async function BlockRoute({ params }: Props) {
  const { id, path = [] } = await params;
  const name = decodeURIComponent(id);
  if (id === 'new' || path[0] === 'edit') return <PublishBlock key={id} id={id === 'new' ? undefined : name} />;
  if (path.length) notFound();
  const [block, versions, content] = await Promise.all([load<Block>(`blocks/${id}`), load<BlockInitial['versions']>(`blocks/${id}/versions`), load<BlockContent>(`blocks/${id}/content?version=latest`)]);
  return <BlockPage key={id} id={name} initial={{ block, versions, content: block?.kind === 'gene' ? content : undefined }} />;
}
