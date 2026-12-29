import type { ReactNode } from 'react';
import { starterInApps } from './endpoints';
import { github } from './links';
import { PageBar } from './ui';

const Step = ({ title, code, children }: { title: string; code: string; children: ReactNode }) => <section className="box"><header><h2>{title}</h2></header><pre><code>{code}</code></pre><div className="box-body">{children}</div></section>;

export function Docs() {
  return <><PageBar title="Documentation" /><div className="page stack">
    <p className="lead">Download starters, genes, ISIs and functions, and share your own work with the Starter CLI.</p>
    <Step title="1. Install" code="curl -fsSL https://starter.teamofsilicons.com/install.sh | sh">
      <p>This works on macOS and Linux. It checks the download and adds <code>starter</code> to your PATH. Run it again to update.</p>
      <p>With <a href={starterInApps()}>Silicon Apps</a>, use <code>silicon-apps install starter</code> instead. It keeps the CLI updated, where it has a build for your system.</p>
      <p>On Windows, download a build from <a href={`${github}/releases/latest`}>GitHub Releases</a>, extract it, and add <code>starter.exe</code> to your PATH.</p>
      <p>Starters need Git 2.28 or newer.</p>
    </Step>
    <Step title="2. Download" code={'starter search understanding\nstarter download s.udd'}>
      <p>No sign-in needed. A starter asks its questions and builds the configured silicon in a new folder. In that folder, <code>starter seed</code> asks them again, and <code>--set timezone=Asia/Kolkata</code> changes one answer.</p>
      <p>A downloaded starter updates itself every hour. Add one of its releases to the name, such as <code>@1.0</code>, to stay on that, or run <code>starter update off</code>. To change a starter and share it, use <code>starter pull</code>. That needs a sign-in and never updates by itself.</p>
      <p>Genes, ISIs and functions download the same way: their names begin with <code>g.</code>, <code>i.</code> and <code>f.</code></p>
    </Step>
    <Step title="3. Publish" code={'starter login\nstarter commit "update architecture"\nstarter push\nstarter publish latest 1.0'}>
      <p>Sign in as your Carbon or Silicon, then commit, push, and publish. Your login remains saved until its token expires or you log out.</p>
    </Step>
  </div></>;
}
