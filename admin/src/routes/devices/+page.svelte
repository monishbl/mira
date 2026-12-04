<script lang="ts">
	import { onMount } from 'svelte';

	type Device = { key: string; name: string; added: number; last_seen: number; connected: boolean };
	type Info = {
		devices: Device[];
		pairing: { code: string; expires_in: number } | null;
		pc_key: string;
		lan_urls: string[];
		presence?: string;
		phone_sleep_idle_min?: number;
	};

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

	// "Sleep with the PC": minutes without keyboard/mouse input before
	// phones go dark (0 = idle never counts; lock, displays off and
	// suspend still do). Stored in config.integrations.
	const idleChoices = [0, 2, 5, 10, 15, 30, 60];
	let sleepMsg = $state('');
	async function setIdle(min: number) {
		try {
			const c = await call('GET', '/api/config');
			c.integrations = { ...(c.integrations ?? {}), phone_sleep_idle_min: min };
			await call('PUT', '/api/config', c);
			sleepMsg = min === 0 ? 'Idle no longer counts.' : `Phones sleep after ${min} min without input.`;
			load();
		} catch (e) {
			err = (e as Error).message;
		}
	}
	const presenceText: Record<string, string> = {
		Active: 'someone is at the PC',
		Locked: 'locked',
		DisplayOff: 'displays off',
		Sleeping: 'going to sleep',
		Idle: 'idle'
	};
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

		<section class="card">
			<div class="row">
				<h2>Sleep with the PC</h2>
				<span class="grow"></span>
				{#if info.presence}<span class="badge" class:off={info.presence !== 'Active'}>{presenceText[info.presence] ?? info.presence}</span>{/if}
			</div>
			<p class="muted">
				Phones with <b>Settings → Display → Sleep with the PC</b> on turn their screen off while this PC is locked, its displays are off,
				it sleeps, or nobody has touched its keyboard or mouse for a while; and back on when you're back.
			</p>
			<label class="idle">
				No input for
				<select value={info.phone_sleep_idle_min ?? 10} onchange={(e) => setIdle(Number((e.currentTarget as HTMLSelectElement).value))}>
					{#each idleChoices as m (m)}
						<option value={m}>{m === 0 ? 'never (idle doesn’t count)' : `${m} min`}</option>
					{/each}
				</select>
			</label>
			{#if sleepMsg}<p class="muted small">{sleepMsg}</p>{/if}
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
	.idle { display: flex; align-items: center; gap: 10px; margin-top: 8px; }
	.code { font: 700 44px/1.1 ui-monospace, monospace; letter-spacing: 0.08em; margin: 12px 0; }
</style>
