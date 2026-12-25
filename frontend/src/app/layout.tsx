import type { Metadata, Viewport } from 'next';
import localFont from 'next/font/local';
import '../styles.css';

// Allo (SIL OFL 1.1), as on accounts.teamofsilicons.com, cut down to the characters and weights this site sets.
const allo = localFont({ src: './fonts/Allo-latin.woff2', weight: '400 600', variable: '--font-allo', display: 'swap' });

const description = 'The shared registry of starters, genes, ISIs and functions for building your next Silicon.';
export const metadata: Metadata = {
  metadataBase: new URL('https://starter.teamofsilicons.com'),
  title: { default: 'Silicon Starter', template: '%s · Silicon Starter' },
  description,
  referrer: 'no-referrer',
  openGraph: { siteName: 'Silicon Starter', type: 'website' },
};
export const viewport: Viewport = { themeColor: '#f7f7f7' };

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return <html lang="en" className={allo.variable}><body>{children}</body></html>;
}
