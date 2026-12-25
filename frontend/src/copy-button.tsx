'use client';

import { useEffect, useState } from 'react';
import { Button, Icon } from './ui';

export function CopyButton({ text, label }: { text: string; label: string }) {
  const [state, setState] = useState<'copied' | 'failed' | ''>('');
  useEffect(() => { if (state) { const timer = window.setTimeout(() => setState(''), 2500); return () => window.clearTimeout(timer); } }, [state]);
  const copy = () => navigator.clipboard.writeText(text).then(() => setState('copied'), () => setState('failed'));
  return <Button className="copy" aria-label={label} onClick={copy}><Icon name={state === 'copied' ? 'check' : 'copy'} size={14} /><span role="status">{state === 'copied' ? 'Copied' : state === 'failed' ? 'Select the text to copy it' : 'Copy'}</span></Button>;
}

/** A terminal command in a box, ready to copy. */
export const Command = ({ children }: { children: string }) => <div className="command"><code>{children}</code><CopyButton text={children} label={`Copy command: ${children}`} /></div>;
