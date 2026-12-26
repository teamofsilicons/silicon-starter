import type { ReactNode } from 'react';
import { starterInApps } from './endpoints';
import { github } from './links';
import { PageBar } from './ui';

const Step = ({ title, code, children }: { title: string; code: string; children: ReactNode }) => <section className="box"><header><h2>{title}</h2></header><pre><code>{code}</code></pre><div className="box-body">{children}</div></section>;

export function Docs() {
  return <><PageBar title="Documentation" /><div className="page stack">
    <p className="lead">Pull starters, download genes, ISIs and functions, and share your own work with the Starter CLI.</p>
    <Step title="1. Install" code="silicon-apps install starter">
      <p>On Linux, install from <a href={starterInApps()}>Silicon Apps</a> to add <code>starter</code> to your PATH. Silicon Apps keeps the CLI updated.</p>
      <p>On macOS or Windows, download a native build from <a href={`${github}/releases/latest`}>GitHub Releases</a>, extract it, and add <code>starter</code> (<code>starter.exe</code> on Windows) to your PATH. Update these installations manually.</p>
      <p>Git is required for repository operations.</p>
    </Step>
    <Step title="2. Pull" code={'starter pull s.classic\nstarter seed\nstarter seed --set waveform=false\nstarter download g.careful\nstarter download i.researcher\nstarter download f.docker'}>
      <p>Pull a starter into a new folder. Templates ask their setup questions and build the configured silicon. Rebuild later with saved answers or change them with <code>--set</code>.</p>
      <p>Use <code>starter download s.classic</code> for an instance that auto-updates by default. Add an <code>@version</code> suffix to pin a download, or run <code>starter update off</code> to stop updates. Developer pulls never auto-update.</p>
    </Step>
    <Step title="3. Publish" code={'starter login\nstarter commit "update architecture"\nstarter push\nstarter publish latest 1.0'}>
      <p>Sign in as your Carbon or Silicon, then commit, push, and publish. Your login remains saved until its token expires or you log out.</p>
    </Step>
  </div></>;
}
