<script lang="ts">
	import { onMount } from 'svelte';

	type Device = { key: string; name: string; added: number; last_seen: number; connected: boolean; via?: string | null; paths?: string[] };
	// The link's path kinds as people call them ("lan" is Wi-Fi or Ethernet:
	// the PC can't tell which the phone uses).
	const pathName: Record<string, string> = { usb: 'USB', tether: 'USB tethering', lan: 'Wi-Fi / Ethernet', remote: 'Remote' };
	const viaText = (d: Device) => {
		if (!d.connected) return 'offline';
		const main = d.via ? pathName[d.via] ?? d.via : 'reconnecting…';
		const standby = (d.paths ?? []).filter((p) => p !== d.via).map((p) => pathName[p] ?? p);
		return standby.length ? `${main} · ${standby.join(', ')} ready` : main;
	};
	type Info = {
		devices: Device[];
		pairing: { code: string; expires_in: number } | null;
		pc_key: string;
		lan_urls: string[];
		presence?: string;
		phone_sleep_idle_min?: number;
	};

	type PairState = { fingerprint: string; discovery: boolean; device_fingerprints: Record<string, string> };

	let info = $state<Info | null>(null);
	let pair = $state<PairState | null>(null);
	let err = $state('');
	let showLegacy = $state(false);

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
	const load = async () => {
		info = await call('GET', '/api/devices').catch((e) => ((err = e.message), info));
		pair = await call('GET', '/api/pair').catch(() => pair);
	};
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
	/** A key's fingerprint as phones and `mirad devices` show it. */
	const dfp = (key: string) => {
		const f = pair?.device_fingerprints[key];
		return f ? fp(f) : `${fp(key)}…`;
	};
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
				<p class="muted">None yet. Open Mira on the phone and plug it in over USB, or pick this PC from its list: the phone shows a code to type here.</p>
			{/if}
			{#each info.devices as d (d.key)}
				<div class="dev">
					<div class="grow">
						<input class="name" value={d.name} onchange={(e) => act(call('PUT', `/api/devices/${d.key}`, { name: (e.currentTarget as HTMLInputElement).value }))} />
						<div class="muted small">key {dfp(d.key)} · last seen {ago(d.last_seen)}</div>
					</div>
					<span class="badge" class:off={!d.connected} title="How it is connected now">{viaText(d)}</span>
					<button onclick={() => confirm(`Revoke ${d.name}? It is disconnected now and must pair again with a code.`) && act(call('DELETE', `/api/devices/${d.key}`))}>Revoke</button>
				</div>
			{/each}
		</section>

		<section class="card">
			<h2>Pair a phone</h2>
			<p>
				On the phone, open Mira and plug it in over USB, or pick <b>{pair ? 'this PC' : 'your PC'}</b> under
				<b>PCs on this network</b>. The phone shows a 6-digit code; a prompt opens here to type it (also
				<code>mirad pair 123456</code>). Nothing pairs without the code.
			</p>
			<p class="muted small">
				USB and Wi-Fi are encrypted (Noise, X25519 + ChaCha20-Poly1305); only paired devices can connect.
				This PC's key: <code>{pair ? fp(pair.fingerprint) : `${fp(info.pc_key)}…`}</code>
			</p>
			{#if pair}
				<label class="toggle">
					<input
						type="checkbox"
						checked={pair.discovery}
						onchange={(e) => act(call('POST', '/api/pair/discovery', { on: (e.currentTarget as HTMLInputElement).checked }))}
					/>
					Show this PC to phones on the network
				</label>
				<p class="muted small">
					Announces the name, OS and key fingerprint on the local network (mDNS), never a secret. Being found grants nothing.
				</p>
			{/if}

			<button class="link" onclick={() => (showLegacy = !showLegacy)}>Pair an older Mira app (before 1.13)…</button>
			{#if showLegacy}
				{#if info.pairing}
					<p>On the older app: <b>Settings → Pair with code</b>, enter this PC's address and:</p>
					<div class="code">{info.pairing.code.slice(0, 3)} {info.pairing.code.slice(3)}</div>
					<p class="muted">Expires in {info.pairing.expires_in}s · works once · 3 tries</p>
					<p class="muted small">PC address: {info.lan_urls.map((u) => u.replace('ws://', '').replace(':7701/link', '')).join(' or ')}</p>
					<button onclick={() => act(call('DELETE', '/api/pairing'))}>Cancel</button>
				{:else}
					<p class="muted small">
						Older apps can't show a code; this PC shows one for them instead. Prefer updating the app (Overview → Update phones):
						this older method is weaker against someone on your network during the two minutes it is open.
					</p>
					<button onclick={() => act(call('POST', '/api/pairing'))}>Show a code for an older app</button>
				{/if}
			{/if}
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
	.dev { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; padding: 12px 0; border-bottom: 1px solid var(--line); }
	.dev:last-child { border-bottom: 0; }
	.grow { flex: 1 1 180px; min-width: 0; }
	.name { font: 600 16px/1.3 'Inter', sans-serif; background: transparent; box-shadow: none; color: var(--text); padding: 3px 6px; margin-left: -6px; border-radius: 10px; width: 100%; }
	.name:hover, .name:focus { box-shadow: inset 0 0 0 1px var(--line); }
	.small { font-size: 12px; }
	.idle { display: flex; align-items: center; gap: 10px; margin-top: 8px; }
	.code { font: 700 44px/1.1 'JetBrains Mono', ui-monospace, monospace; letter-spacing: 0.08em; margin: 12px 0; }
	.toggle { display: flex; align-items: center; gap: 8px; margin-top: 12px; }
	.link { border: 0; background: transparent; color: var(--link); box-shadow: none; padding: 0; margin-top: 14px; }
</style>
