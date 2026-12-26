import type { NextConfig } from 'next';

const config: NextConfig = {
  poweredByHeader: false,
  // Public pages are cached for a minute; no visitor is ever served a copy older than five.
  expireTime: 300,
  async redirects() {
    const home = (key: 'q' | 'owner') => ({ source: '/', has: [{ type: 'query' as const, key }], destination: '/explore', permanent: false });
    return [
      ...(['starter', 'gene', 'isi', 'function'] as const).map(value => ({ source: '/', has: [{ type: 'query' as const, key: 'type', value }], destination: `/${value}s`, permanent: false })),
      home('q'), home('owner'),
      { source: '/', has: [{ type: 'cookie', key: 'starter_session' }], destination: '/explore', permanent: false },
    ];
  },
  async rewrites() {
    return [{ source: '/install.sh', destination: 'https://github.com/teamofsilicons/silicon-starter/releases/latest/download/install.sh' }];
  },
};

export default config;
