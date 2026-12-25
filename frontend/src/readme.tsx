import type { ReactNode } from 'react';

const ITEM = /^\s*(?:[-*+]|\d+[.)])\s+/;
const BLOCK = /^\s*(?:```|#{1,6}\s|>|\||(?:[-*+]|\d+[.)])\s)/;

// shortcut: renders common README blocks as safe JSX; use a Markdown parser when full CommonMark (nested lists, HTML) is needed.
export function Readme({ content, link: resolveLink }: { content: string; link: (path: string) => string }) {
  const inline = (text: string): ReactNode => text.split(/(`[^`]+`|\*\*[^*]+\*\*|\[[^\]]+\]\([^\s)]+\))/g).map((part, index) => {
    if (part.startsWith('`')) return <code key={index}>{part.slice(1, -1)}</code>;
    if (part.startsWith('**')) return <strong key={index}>{part.slice(2, -2)}</strong>;
    const link = /^\[([^\]]+)\]\(([^\s)]+)\)$/.exec(part);
    if (link) {
      const href = /^(https?:|mailto:)/i.test(link[2]) ? link[2] : /^[a-z][a-z\d+.-]*:|^\/\//i.test(link[2]) ? '' : resolveLink(link[2]);
      return href ? <a key={index} href={href}>{link[1]}</a> : link[1];
    }
    return part;
  });
  const lines = content.split('\n');
  const nodes: ReactNode[] = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i], key = i;
    // Collects this line and the following ones that belong to the same block.
    const take = (belongs: (line: string) => boolean) => { const block = [line]; while (i + 1 < lines.length && belongs(lines[i + 1])) block.push(lines[++i]); return block; };
    if (/^\s*```/.test(line)) {
      const code: string[] = [];
      while (++i < lines.length && !/^\s*```/.test(lines[i])) code.push(lines[i]);
      nodes.push(<pre key={key}><code>{code.join('\n')}</code></pre>);
    } else if (/^#{1,6}\s/.test(line)) {
      const level = line.indexOf(' '), Heading = level === 1 ? 'h2' : level === 2 ? 'h3' : 'h4';
      nodes.push(<Heading key={key}>{inline(line.slice(level + 1))}</Heading>);
    } else if (ITEM.test(line)) {
      const List = /^\s*\d/.test(line) ? 'ol' : 'ul';
      const items: string[] = [];
      for (const part of take(next => ITEM.test(next) || /^\s+\S/.test(next))) ITEM.test(part) ? items.push(part.replace(ITEM, '')) : items.push(`${items.pop()} ${part.trim()}`);
      nodes.push(<List key={key}>{items.map((item, index) => <li key={index}>{inline(item)}</li>)}</List>);
    } else if (/^\s*\|/.test(line)) {
      const [head, ...rows] = take(next => /^\s*\|/.test(next)).filter(row => !/^[\s|:-]+$/.test(row)).map(row => row.trim().replace(/^\||\|$/g, '').split('|').map(cell => cell.trim()));
      if (head) nodes.push(<div key={key} className="table"><table><thead><tr>{head.map((cell, index) => <th key={index}>{inline(cell)}</th>)}</tr></thead><tbody>{rows.map((row, index) => <tr key={index}>{row.map((cell, index) => <td key={index}>{inline(cell)}</td>)}</tr>)}</tbody></table></div>);
    } else if (/^\s*>/.test(line)) nodes.push(<blockquote key={key}>{inline(take(next => /^\s*>/.test(next)).map(part => part.replace(/^\s*>\s?/, '')).join(' '))}</blockquote>);
    else if (line.trim()) nodes.push(<p key={key}>{inline(take(next => !!next.trim() && !BLOCK.test(next)).join(' '))}</p>);
  }
  return <div className="markdown">{nodes}</div>;
}
