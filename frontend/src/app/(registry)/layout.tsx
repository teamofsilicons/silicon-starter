import { SessionProvider } from '../../session';
import { Shell } from '../../shell';

export default function RegistryLayout({ children }: { children: React.ReactNode }) {
  return <SessionProvider><Shell>{children}</Shell></SessionProvider>;
}
