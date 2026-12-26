import { NextResponse, type NextRequest } from 'next/server';
import { starterBackend } from './endpoints';

/** Passes the browser's API and sign-in calls to Starter's server, so its cookies stay on this site. */
export function proxy(request: NextRequest) {
  const url = new URL(starterBackend());
  url.pathname = request.nextUrl.pathname;
  url.search = request.nextUrl.search;
  return NextResponse.rewrite(url);
}
// `/auth/callback` is a page of this site; it calls the server itself.
export const config = { matcher: ['/api/:path*', '/auth/((?!callback$).*)'] };
