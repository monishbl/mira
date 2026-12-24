<script lang="ts">
	import '../app.css';
	import { page } from '$app/state';
	import PairPrompt from '#lib/PairPrompt.svelte';
	import { onMount } from 'svelte';
	let { children } = $props();
	// Opened without the tray's link (a bookmark, typed address): the API
	// needs the panel's sign-in cookie, which the tray / Start menu set.
	let signedOut = $state(false);
	onMount(() => {
		fetch('/api/status').then((r) => (signedOut = r.status === 401)).catch(() => {});
	});
	// Material icon paths (24×24), drawn inline: the panel loads nothing from the internet.
	// Grouped like the phone's settings: what's on the phone, what it controls, what it connects to.
	const groups: { title: string | null; items: { href: string; label: string; icon: string }[] }[] = [
		{ title: null, items: [
			{ href: '/', label: 'Overview', icon: 'M3 13h8V3H3v10zm0 8h8v-6H3v6zm10 0h8V11h-8v10zm0-18v6h8V3h-8z' },
		] },
		{ title: 'Phone', items: [
			{ href: '/layout', label: 'Screens & widgets', icon: 'M3 3v8h8V3H3zm6 6H5V5h4v4zm-6 4v8h8v-8H3zm6 6H5v-4h4v4zm4-16v8h8V3h-8zm6 6h-4V5h4v4zm-6 4v8h8v-8h-8zm6 6h-4v-4h4v4z' },
			{ href: '/devices', label: 'Phones & pairing', icon: 'M17 1.01L7 1c-1.1 0-2 .9-2 2v18c0 1.1.9 2 2 2h10c1.1 0 2-.9 2-2V3c0-1.1-.9-1.99-2-1.99zM17 19H7V5h10v14z' },
			{ href: '/files', label: 'Files', icon: 'M10 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z' },
		] },
		{ title: 'Controls', items: [
			{ href: '/audio', label: 'Sound', icon: 'M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z' },
			{ href: '/desktop', label: 'Windows & displays', icon: 'M21 2H3c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h7v2H8v2h8v-2h-2v-2h7c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm0 14H3V4h18v12z' },
			{ href: '/notes', label: 'Checklists', icon: 'M3 13h2v-2H3v2zm0 4h2v-2H3v2zm0-8h2V7H3v2zm4 4h14v-2H7v2zm0 4h14v-2H7v2zM7 7v2h14V7H7z' },
			{ href: '/rules', label: 'Automations', icon: 'M11 21h-1l1-7H7.5c-.88 0-.33-.75-.31-.78C8.48 10.94 10.42 7.54 13.01 3h1l-1 7h3.51c.4 0 .62.19.4.66C12.97 17.55 11 21 11 21z' },
		] },
		{ title: 'Connect', items: [
			{ href: '/integrations', label: 'Apps & services', icon: 'M20.5 11H19V7c0-1.1-.9-2-2-2h-4V3.5C13 2.12 11.88 1 10.5 1S8 2.12 8 3.5V5H4c-1.1 0-2 .9-2 2v3.8h1.5c1.49 0 2.7 1.21 2.7 2.7s-1.21 2.7-2.7 2.7H2V20c0 1.1.9 2 2 2h3.8v-1.5c0-1.49 1.21-2.7 2.7-2.7s2.7 1.21 2.7 2.7V22H17c1.1 0 2-.9 2-2v-4h1.5c1.38 0 2.5-1.12 2.5-2.5S21.88 11 20.5 11z' },
			{ href: '/ask', label: 'AI questions', icon: 'M20 2H4c-1.1 0-2 .9-2 2v18l4-4h14c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm-7 12h-2v-2h2v2zm0-4h-2V6h2v4z' },
			{ href: '/dev', label: 'Developer tools', icon: 'M9.4 16.6L4.8 12l4.6-4.6L8 6l-6 6 6 6 1.4-1.4zm5.2 0l4.6-4.6-4.6-4.6L16 6l6 6-6 6-1.4-1.4z' },
		] },
		{ title: 'Computer', items: [
			{ href: '/pc', label: 'This computer', icon: 'M20 18c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2H4c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2H0v2h24v-2h-4zM4 6h16v10H4V6z' },
		] },
	];
</script>

<svelte:head><title>Mira</title></svelte:head>

<div class="shell">
	<aside>
		<div class="brand">
			<img class="mark" src="/favicon.svg" alt="" aria-hidden="true" />
			<span>Mira</span>
		</div>
		<nav>
			{#each groups as g, gi (gi)}
				{#if g.title}<p class="group">{g.title}</p>{/if}
				{#each g.items as n (n.href)}
					<a href={n.href} class:active={page.url.pathname === n.href}>
						<svg viewBox="0 0 24 24" aria-hidden="true"><path d={n.icon} /></svg>
						<span>{n.label}</span>
					</a>
				{/each}
			{/each}
		</nav>
	</aside>
	<main>
		{#if signedOut}
			<div class="signin">
				<h1>Open Mira from your computer</h1>
				<p>For safety, only Mira itself can open this panel. Click Mira's tray icon, use <b>Mira admin panel</b> in the Start menu, or run <code>mirad admin</code>.</p>
			</div>
		{:else}
			{@render children()}
		{/if}
	</main>
</div>
{#if !signedOut}<PairPrompt />{/if}

<style>
	.signin { max-width: 520px; margin: 12vh auto; text-align: center; }
	.signin h1 { font-size: 24px; margin-bottom: 12px; }
	.signin p { color: var(--muted, #666); line-height: 1.5; }
	.shell { display: grid; grid-template-columns: 232px 1fr; min-height: 100vh; }
	aside { position: sticky; top: 0; height: 100vh; overflow-y: auto; padding: 26px 14px; }
	.brand { display: flex; align-items: center; gap: 12px; font-weight: 700; font-size: 21px; letter-spacing: -0.02em; color: var(--ink); padding: 0 12px 26px; }
	/* The app's glow: a white dot with a soft halo. */
	.mark { width: 26px; height: 26px; }
	nav { display: flex; flex-direction: column; gap: 2px; }
	.group { margin: 18px 14px 6px; font: 500 10.5px/1 'JetBrains Mono', monospace; letter-spacing: .12em; text-transform: uppercase; color: var(--ink4); }
	nav a {
		display: flex; align-items: center; gap: 12px; height: 42px; padding: 0 14px; border-radius: 15px;
		color: var(--ink2); text-decoration: none; font-weight: 600; font-size: 14px;
		transition: background 0.18s var(--ease), color 0.18s var(--ease);
	}
	nav a svg { width: 19px; height: 19px; fill: currentColor; flex: none; opacity: 0.9; }
	nav a:hover { background: var(--row); color: var(--ink); text-decoration: none; }
	nav a.active { background: #fff; color: #000; }
	main { padding: 34px 40px 60px; max-width: 1240px; min-width: 0; }
	@media (max-width: 760px) {
		.shell { grid-template-columns: 1fr; }
		aside { position: static; height: auto; padding: 16px 12px 0; }
		.brand { padding-bottom: 12px; }
		nav { flex-direction: row; overflow-x: auto; gap: 4px; padding-bottom: 6px; }
		nav a { flex: none; }
		.group { display: none; }
		main { padding: 20px 16px 40px; }
	}
</style>
