import type { Metadata } from 'next';
import { Suspense } from 'react';
import { Publish, PublishChoices } from '../../../block-pages';

export const metadata: Metadata = { title: 'Publish' };
export default function NewPage() { return <Suspense fallback={<PublishChoices />}><Publish /></Suspense>; }
