import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';
// @ts-ignore: no Node type definitions in this project
import { readFileSync } from 'node:fs';
// @ts-ignore
import { homedir } from 'node:os';

// `pnpm dev`: sign the proxied calls with this user's admin token.
let token = '';
try {
	token = readFileSync(`${homedir()}/.config/mira/admin.token`, 'utf8').trim();
} catch {}

export default defineConfig({
	plugins: [
		sveltekit({
			compilerOptions: {
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			// Static SPA, embedded into mirad at build time.
			adapter: adapter({ fallback: 'index.html' })
		})
	],
	server: {
		// `pnpm dev` talks to a running mirad.
		proxy: { '/api': { target: 'http://127.0.0.1:7700', changeOrigin: true, headers: { authorization: `Bearer ${token}` } } }
	}
});
