import { starterBackend, starterInApps } from '../../endpoints';
import { accountsPages } from '../../server';
import { SessionProvider } from '../../session';
import { Shell } from '../../shell';

export default async function RegistryLayout({ children }: { children: React.ReactNode }) {
  return <SessionProvider backend={starterBackend()}><Shell apps={starterInApps()} accounts={await accountsPages()}>{children}</Shell></SessionProvider>;
}
