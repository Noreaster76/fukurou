import tailwindcss from '@tailwindcss/vite';
import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

// Local development (cloud/dev.sh) serves media from a bucket on this
// machine; production builds never set this.
// (globalThis.process: this file runs in Node, but the type checker doesn't
// include Node's types.)
const env = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env ?? {};
// (A CSP source like 'http://localhost:7070'; the cast satisfies SvelteKit's types.)
const devBucket = (env.FUKUROU_DEV_BUCKET_ORIGIN ? [env.FUKUROU_DEV_BUCKET_ORIGIN] : []) as `http://localhost:${number}`[];

export default defineConfig({
	plugins: [
		tailwindcss(),
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except for libraries. Can be removed in svelte 6.
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},

			// Build to plain static files (web/build) served by the Rust app.
			// `fallback` makes it a single-page app: the Rust server returns
			// index.html for unknown paths and the client-side router takes over.
			adapter: adapter({ fallback: 'index.html' }),

			// SvelteKit writes a Content-Security-Policy <meta> tag into each page,
			// with hashes of its own inline bootstrap script, so no other script can
			// run. The Rust server adds the directives a <meta> tag can't express
			// (frame-ancestors, etc.).
			csp: {
				mode: 'hash',
				directives: {
					'default-src': ['self'],
					'script-src': ['self'],
					// Svelte transitions set inline styles.
					'style-src': ['self', 'unsafe-inline'],
					// Clips and stills come straight from the (private) Tigris bucket
					// via short-lived signed URLs.
					'img-src': ['self', 'data:', 'blob:', 'https://*.fly.storage.tigris.dev', ...devBucket],
					'media-src': ['self', 'blob:', 'https://*.fly.storage.tigris.dev', ...devBucket],
					'connect-src': ['self'],
					'object-src': ['none'],
					'base-uri': ['self']
				}
			}
		})
	],
	server: {
		// `npm run dev` (hot-reloading front end on :5173) forwards API calls to
		// the Rust server on :3000.
		proxy: {
			'/api': 'http://localhost:3000',
			'/healthz': 'http://localhost:3000'
		}
	}
});
