<script lang="ts">
	import { onMount } from 'svelte';

	type Device = { key: string; name: string; added: number; last_seen: number; connected: boolean };
	type Info = { devices: Device[]; pairing: { code: string; expires_in: number } | null; pc_key: string; lan_urls: string[] };

	let info = $state<Info | null>(null);
	let err = $state('');

	async function call(method: string, path: string, body?: unknown) {
		const r = await fetch(path, {
			method,
			headers: body ? { 'content-type': 'application/json' } : {},
			body: body ? JSON.stringify(body) : undefined
		});
		const d = await r.json().catch(() => ({}));
		if (!r.ok || d.error) throw new Error(d.error ?? r.statusText);
		return d;
	}
	const load = async () => (info = await call('GET', '/api/devices').catch((e) => ((err = e.message), info)));
	onMount(() => {
		load();
		const t = setInterval(load, 1000);
		return () => clearInterval(t);
	});

	const ago = (t: number) => {
		if (!t) return 'never';
		const s = Math.floor(Date.now() / 1000) - t;
		return s < 60 ? 'just now' : s < 3600 ? `${Math.floor(s / 60)} min ago` : s < 86400 ? `${Math.floor(s / 3600)} h ago` : `${Math.floor(s / 86400)} d ago`;
	};
	const fp = (k: string) => k.slice(0, 16).match(/.{4}/g)!.join(' ');
	const act = (p: Promise<unknown>) => p.then(load).catch((e) => (err = e.message));
</script>

<h1>Devices</h1>
{#if err}<p class="error">{err}</p>{/if}

{#if info}
	<div class="grid">
		<section class="card">
			<h2>Paired devices</h2>
			{#if info.devices.length === 0}
				<p class="muted">None yet. Plug a phone in over USB once (it pairs automatically), or pair over Wi-Fi with a code.</p>
			{/if}
			{#each info.devices as d (d.key)}
				<div class="dev">
					<div class="grow">
						<input class="name" value={d.name} onchange={(e) => act(call('PUT', `/api/devices/${d.key}`, { name: (e.currentTarget as HTMLInputElement).value }))} />
						<div class="muted small">key {fp(d.key)}… · seen {ago(d.last_seen)}</div>
					</div>
					<span class="badge" class:off={!d.connected}>{d.connected ? 'connected' : 'offline'}</span>
					<button onclick={() => confirm(`Remove ${d.name}? It will need to pair again.`) && act(call('DELETE', `/api/devices/${d.key}`))}>Remove</button>
				</div>
			{/each}
		</section>

		<section class="card">
			<h2>Pair without USB</h2>
			{#if info.pairing}
				<p>On the phone: <b>Settings → Pair with code</b>, enter this PC's address and:</p>
				<div class="code">{info.pairing.code.slice(0, 3)} {info.pairing.code.slice(3)}</div>
				<p class="muted">Expires in {info.pairing.expires_in}s · works once · 5 tries</p>
				<p class="muted small">PC address: {info.lan_urls.map((u) => u.replace('ws://', '').replace(':7701/link', '')).join(' or ')}</p>
				<button onclick={() => act(call('DELETE', '/api/pairing'))}>Cancel</button>
			{:else}
				<p class="muted">Plugging in over USB pairs automatically. Without a cable, show a one-time code here and type it on the phone.</p>
				<button class="primary" onclick={() => act(call('POST', '/api/pairing'))}>Show pairing code</button>
			{/if}
			<p class="muted small" style="margin-top:16px">
				All Wi-Fi traffic is encrypted (Noise, X25519 + ChaCha20-Poly1305). Only paired devices can connect.
				This PC's key: <code>{fp(info.pc_key)}…</code>
			</p>
		</section>
	</div>
{/if}

<style>
	.dev { display: flex; align-items: center; gap: 12px; padding: 10px 0; border-bottom: 1px solid var(--line); }
	.dev:last-child { border-bottom: 0; }
	.grow { flex: 1; min-width: 0; }
	.name { font: inherit; font-weight: 600; border: 1px solid transparent; background: transparent; color: var(--text); padding: 2px 4px; border-radius: 6px; width: 100%; }
	.name:hover, .name:focus { border-color: var(--line); }
	.small { font-size: 12px; }
	.code { font: 700 44px/1.1 ui-monospace, monospace; letter-spacing: 0.08em; margin: 12px 0; }
</style>
