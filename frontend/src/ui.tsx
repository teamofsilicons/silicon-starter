import type { ButtonHTMLAttributes, InputHTMLAttributes, ReactNode, SelectHTMLAttributes, TextareaHTMLAttributes } from 'react';

// Outlines from Lucide (ISC licence), inlined so a page ships only the icons it can draw.
const icons = {
  gene: 'm10 16 1.5 1.5M14 8l-1.5-1.5M15 2c-1.8 2-2.52 4-2.8 6m4.3 2.5 1 1M17 6l-2.9-2.9M2 15c6.67-6 13.33 0 20-6m-2 0 .9.9M3.1 14.1 4 15m2.5-2.5 1 1M7 18l2.9 2.9M9 22c1.8-2 2.52-4 2.8-6',
  isi: 'M12 8V4H8M6 8h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2ZM2 14h2m16 0h2m-7-1v2m-6-2v2',
  function: 'm18 16 4-4-4-4M6 8l-4 4 4 4m8.5-12-5 16',
  starter: 'M17 16h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1v-4a1 1 0 0 1 1-1ZM3 16h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1v-4a1 1 0 0 1 1-1Zm7-14h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1ZM5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3m-7-4V8',
  all: 'M4 3h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1Zm11 0h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-5a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1Zm0 11h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-5a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1ZM4 14h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1Z',
  search: 'm21 21-4.34-4.34M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0Z',
  updown: 'm7 15 5 5 5-5M7 9l5-5 5 5', down: 'm6 9 6 6 6-6', right: 'm9 18 6-6-6-6', plus: 'M5 12h14M12 5v14', check: 'M20 6 9 17l-5-5',
  star: 'M11.5 2.3a.53.53 0 0 1 1 0l2.3 4.7a2.12 2.12 0 0 0 1.6 1.15l5.16.76a.53.53 0 0 1 .3.9l-3.74 3.64a2.12 2.12 0 0 0-.6 1.88l.87 5.14a.53.53 0 0 1-.77.56l-4.62-2.43a2.12 2.12 0 0 0-1.97 0L6.4 21a.53.53 0 0 1-.77-.56l.88-5.14a2.12 2.12 0 0 0-.6-1.88L2.16 9.8a.53.53 0 0 1 .3-.9l5.16-.76A2.12 2.12 0 0 0 9.2 6.98z',
  download: 'M12 15V3m9 12v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4m4-5 5 5 5-5',
  copy: 'M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2ZM4 16a2 2 0 0 1-2-2V4c0-1.1.9-2 2-2h10a2 2 0 0 1 2 2',
  book: 'M12 5v16m8-2a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2h-4a5 5 0 0 0-4 2 5 5 0 0 0-4-2H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h4a5 5 0 0 1 4 2 5 5 0 0 1 4-2z',
  folder: 'M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z',
  file: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.7.7l3.6 3.6A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2zm8-20v5a1 1 0 0 0 1 1h5',
  releases: 'M12.59 2.59A2 2 0 0 0 11.17 2H4a2 2 0 0 0-2 2v7.17a2 2 0 0 0 .59 1.42l8.7 8.7a2.43 2.43 0 0 0 3.42 0l6.58-6.58a2.43 2.43 0 0 0 0-3.42zM7.5 7.5h.01',
  discussions: 'M16 10a2 2 0 0 1-2 2H6.83a2 2 0 0 0-1.42.59l-2.2 2.2a.71.71 0 0 1-1.21-.5V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2zm4-1a2 2 0 0 1 2 2v10.29a.71.71 0 0 1-1.21.5l-2.2-2.2a2 2 0 0 0-1.42-.59H10a2 2 0 0 1-2-2v-1',
  template: 'M12 19h8M4 17l6-6-6-6', out: 'M7 7h10v10M7 17 17 7',
};
export type IconName = keyof typeof icons;

export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return <svg className="icon" width={size} height={size} viewBox="0 0 24 24" aria-hidden="true"><path d={icons[name]} /></svg>;
}

/** Team of Silicons' mark: a square beside a circle. */
export const Glyph = () => <svg className="glyph" viewBox="0 0 24 11" aria-hidden="true"><rect width="11" height="11" rx="2" /><circle cx="18.5" cy="5.5" r="5.5" /></svg>;

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & { variant?: 'primary' | 'ghost' };
export function Button({ variant, className = '', ...props }: ButtonProps) {
  return <button type="button" {...props} className={`button ${variant || ''} ${className}`} />;
}

export function Badge({ children }: { children: ReactNode }) { return <span className="badge">{children}</span>; }

export function PageBar({ title, children }: { title: ReactNode; children?: ReactNode }) {
  return <header className="page-bar"><h1>{title}</h1>{children && <div className="page-actions">{children}</div>}</header>;
}

type FieldProps = { label: string; hint?: ReactNode; prefix?: string };
function Field({ label, hint, prefix, children }: FieldProps & { children: ReactNode }) {
  return <label className="field"><span className="field-label">{label}</span><span className="control">{prefix && <code>{prefix}</code>}{children}</span>{hint && <span className="field-hint">{hint}</span>}</label>;
}
export function Input({ label, hint, prefix, ...props }: FieldProps & Omit<InputHTMLAttributes<HTMLInputElement>, 'prefix'>) {
  return <Field label={label} hint={hint} prefix={prefix}><input {...props} /></Field>;
}
export function Textarea({ label, hint, ...props }: FieldProps & Omit<TextareaHTMLAttributes<HTMLTextAreaElement>, 'prefix'>) {
  return <Field label={label} hint={hint}><textarea {...props} /></Field>;
}
export function Select({ label, hint, options, ...props }: FieldProps & Omit<SelectHTMLAttributes<HTMLSelectElement>, 'prefix'> & { options: { value: string; label: string }[] }) {
  return <Field label={label} hint={hint}><select {...props}>{options.map(option => <option key={option.value} value={option.value}>{option.label}</option>)}</select><Icon name="down" size={16} /></Field>;
}
