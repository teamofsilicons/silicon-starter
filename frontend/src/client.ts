import { createApi } from './api';

export const API = process.env.NEXT_PUBLIC_API_URL || '';
export const client = createApi(API);
export const api = client.request;
export const message = (error: unknown) => error instanceof Error ? error.message : String(error);
