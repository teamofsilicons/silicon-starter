import type { Metadata } from 'next';
import { catalogTypes } from '../../../catalog';
import { Explore } from '../../../explore';
import { loadCatalog } from '../../../server';

type Props = { params: Promise<{ section: string }> };
const typeOf = (section: string) => catalogTypes.find(type => `${type.kind}s` === section);
export const revalidate = 60;
export const dynamicParams = false;
export const generateStaticParams = () => ['explore', 'blocks', ...catalogTypes.map(type => `${type.kind}s`)].map(section => ({ section }));

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const type = typeOf((await params).section);
  return { title: type?.plural || 'Explore', ...(type && { description: `${type.description} ${type.detail}` }) };
}
export default async function SectionPage({ params }: Props) {
  return <Explore kind={typeOf((await params).section)?.kind || ''} items={await loadCatalog()} />;
}
