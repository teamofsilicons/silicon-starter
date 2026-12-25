import { isReadme } from '../../../../../links';
import { RepositorySection } from '../../../../../repository-page';
import { load, loadCatalog } from '../../../../../server';
import type { Repository } from '../../../../../shared';

export const revalidate = 60;
export const generateStaticParams = async () => (await loadCatalog() || []).filter(item => !('kind' in item)).map(item => ({ id: item.id, path: [] }));

export default async function StarterPage({ params }: { params: Promise<{ id: string; path?: string[] }> }) {
  const { id, path: [section = 'code', ...rest] = [] } = await params;
  const path = rest.map(decodeURIComponent).join('/');
  const repository = ['code', 'tree', 'blob'].includes(section) ? await load<Repository>(`starters/${id}/files`) : undefined;
  const file = repository?.files.find(file => section === 'blob' ? file.path === path : isReadme(file.path, path));
  return <RepositorySection section={section} path={path} content={file?.content} />;
}
