<script lang="ts">
	import '../app.css';
	import { page } from '$app/state';
	import PairPrompt from '#lib/PairPrompt.svelte';
	let { children } = $props();
	const nav = [
		{ href: '/', label: 'Overview' },
		{ href: '/pc', label: 'This PC' },
		{ href: '/layout', label: 'Layout' },
		{ href: '/devices', label: 'Devices' },
		{ href: '/files', label: 'Files' },
		{ href: '/notes', label: 'Notes' },
		{ href: '/rules', label: 'Rules' },
		{ href: '/desktop', label: 'Desktop' },
		{ href: '/audio', label: 'Audio' },
		{ href: '/dev', label: 'Dev' },
		{ href: '/integrations', label: 'Integrations' }
	];
</script>

<svelte:head><title>Mira</title></svelte:head>

<div class="shell">
	<aside>
		<div class="brand"><span class="dot"></span>Mira</div>
		<nav>
			{#each nav as n (n.href)}
				<a href={n.href} class:active={page.url.pathname === n.href}>{n.label}</a>
			{/each}
		</nav>
	</aside>
	<main>{@render children()}</main>
</div>
<PairPrompt />

<style>
	.shell { display: grid; grid-template-columns: 200px 1fr; min-height: 100vh; }
	aside { border-right: 1px solid var(--line); padding: 20px 12px; background: var(--panel); }
	.brand { display: flex; align-items: center; gap: 10px; font-weight: 700; font-size: 17px; padding: 0 10px 20px; }
	.dot { width: 14px; height: 14px; border-radius: 5px; background: linear-gradient(135deg, var(--accent), #c084fc); }
	nav { display: flex; flex-direction: column; gap: 2px; }
	nav a { color: var(--muted); text-decoration: none; padding: 8px 10px; border-radius: 8px; }
	nav a:hover { color: var(--text); }
	nav a.active { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
	main { padding: 28px 32px; max-width: 1200px; }
	@media (max-width: 700px) { .shell { grid-template-columns: 1fr; } aside { border: 0; } }
</style>
