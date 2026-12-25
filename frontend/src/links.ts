import type { RepoFile, Repository } from './shared';

export const repoUrl = (id: string, tab = 'code', path = '') => `/starters/${encodeURIComponent(id)}${tab === 'code' ? '' : `/${tab}`}${path ? `/${path.split('/').map(encodeURIComponent).join('/')}` : ''}`;
export const blockUrl = (id: string) => `/blocks/${encodeURIComponent(id)}`;
export const ownerUrl = (owner: string) => `/explore?owner=${encodeURIComponent(owner)}`;
export const fileSize = (file: RepoFile) => file.size ?? (file.content === null ? undefined : new TextEncoder().encode(file.content).length);
export const sizeLabel = (file: RepoFile) => {
  const bytes = fileSize(file);
  return bytes === undefined ? 'Size unavailable' : bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KB`;
};
export const isReadme = (path: string, folder: string) => path.slice(0, path.lastIndexOf('/') + 1) === (folder && `${folder}/`) && /^readme(?:\.md|\.markdown|\.txt)?$/i.test(path.split('/').pop() || '');
export const github = 'https://github.com/teamofsilicons/silicon-starter';
/** File contents are heavy, so the shared layout lists files by size and each page brings only the one it shows. */
export const withoutContents = (repository?: Repository): Repository | undefined => repository && { ...repository, files: repository.files.map(file => ({ ...file, size: fileSize(file), content: null })) };
