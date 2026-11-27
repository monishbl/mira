import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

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
		proxy: { '/api': { target: 'http://127.0.0.1:7700', changeOrigin: true } }
	}
});
