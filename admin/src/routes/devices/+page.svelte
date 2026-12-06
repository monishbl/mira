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
	// This PC's Tailscale address (100.64.0.0/10), if Mira found one at start.
	const tailnet = $derived(
		info?.lan_urls
			.map((u) => u.replace(/^wss?:\/\//, '').replace(/:\d+\/link$/, ''))
			.find((h) => { const o = h.split('.').map(Number); return o.length === 4 && o[0] === 100 && o[1] >= 64 && o[1] < 128; }) ?? null
	);
	let pair = $state<PairState | null>(null);
	// Windows: networks set to Public block phones over Wi-Fi.
	let publicNets = $state<{ index: number; name: string }[]>([]);
	let netMsg = $state('');
	onMount(() => {
		fetch('/api/network').then((r) => r.json()).then((r) => (publicNets = r.public ?? [])).catch(() => {});
	});
	// Windows: the virtual microphone the phone's mic plays into (VB-CABLE).
	let vmic = $state<{ windows: boolean; cables: string[] } | null>(null);
	let vmicMsg = $state('');
	onMount(() => {
		fetch('/api/virtual-mic').then((r) => r.json()).then((r) => (vmic = r)).catch(() => {});
	});
	async function installCable() {
		vmicMsg = 'Installing… allow it in the Windows prompt.';
		const r = await fetch('/api/virtual-mic/install', { method: 'POST' }).then((r) => r.json());
		if (r.error) vmicMsg = r.error;
		else {
			vmic = { windows: true, cables: r.cables ?? [] };
			vmicMsg = 'Installed. In your apps, pick “CABLE Output” as the microphone.';
		}
	}
	async function makePrivate() {
		netMsg = 'Windows asks for permission…';
		const r = await fetch('/api/network/private', { method: 'POST' }).then((r) => r.json());
		netMsg = r.error ?? 'Allow it in the Windows prompt, then phones connect over Wi-Fi.';
		setTimeout(() => fetch('/api/network').then((r) => r.json()).then((r) => (publicNets = r.public ?? [])), 8000);
	}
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

<h1>Phones &amp; pairing</h1>
{#if err}<p class="error">{err}</p>{/if}

{#if info}
	<div class="grid">
		<section class="card">
			<h2>Paired phones</h2>
			{#if info.devices.length === 0}
				<p class="muted">None yet. Open Mira on the phone and plug it in over USB, or pick this PC from its list: the phone shows a code to type here.</p>
			{/if}
			{#each info.devices as d (d.key)}
				<div class="dev">
					<div class="grow">
						<input class="name" value={d.name} onchange={(e) => act(call('PUT', `/api/devices/${d.key}`, { name: (e.currentTarget as HTMLInputElement).value }))} />
						<div class="muted small">Last seen {ago(d.last_seen)}</div>
					</div>
					<span class="badge" class:off={!d.connected} title="How it is connected now">{viaText(d)}</span>
					<button onclick={() => confirm(`Remove ${d.name}? It disconnects now and has to pair again with a code to come back.`) && act(call('DELETE', `/api/devices/${d.key}`))}>Remove</button>
				</div>
			{/each}
		</section>

		<section class="card">
			<h2>Pair a phone</h2>
			<p>
				Open Mira on the phone, then plug it in with a USB cable or pick <b>{pair ? 'this PC' : 'your PC'}</b> under
				<b>PCs on this network</b>. The phone shows a 6-digit code: type it in the box that opens here.
				Nothing connects without that code.
			</p>
			<p class="muted small">
				Everything between your phones and this PC is encrypted, and only paired phones can connect.
				This PC's ID: <code>{pair ? fp(pair.fingerprint) : `${fp(info.pc_key)}…`}</code>
			</p>
			{#if pair}
				<label class="toggle">
					<input
						type="checkbox"
						checked={pair.discovery}
						onchange={(e) => act(call('POST', '/api/pair/discovery', { on: (e.currentTarget as HTMLInputElement).checked }))}
					/>
					Let phones on this Wi-Fi find this PC
				</label>
				<p class="muted small">
					Phones see this PC's name in their list. Finding it isn't enough to connect: they still need the code.
				</p>
			{/if}

			<button class="link" onclick={() => (showLegacy = !showLegacy)}>Pair an old version of the app…</button>
			{#if showLegacy}
				{#if info.pairing}
					<p>On the old app: <b>Settings → Pair with code</b>, enter this PC's address and this code:</p>
					<div class="code">{info.pairing.code.slice(0, 3)} {info.pairing.code.slice(3)}</div>
					<p class="muted">Works once, for {info.pairing.expires_in} more seconds · 3 tries</p>
					<p class="muted small">PC address: {info.lan_urls.map((u) => u.replace('ws://', '').replace(':7701/link', '')).join(' or ')}</p>
					<button onclick={() => act(call('DELETE', '/api/pairing'))}>Cancel</button>
				{:else}
					<p class="muted small">
						Old versions of the app can't show a code, so this PC shows one instead. Updating the app
						(Overview → Update phones) is safer.
					</p>
					<button onclick={() => act(call('POST', '/api/pairing'))}>Show a code for an older app</button>
				{/if}
			{/if}
		</section>

		<section class="card">
			<div class="row">
				<h2>Screen sleep</h2>
				<span class="grow"></span>
				{#if info.presence}<span class="badge" class:off={info.presence !== 'Active'}>{presenceText[info.presence] ?? info.presence}</span>{/if}
			</div>
			<p class="muted">
				Phones with <b>Settings → Display → Sleep with the PC</b> turned on go dark when you lock or leave this PC,
				and light up again when you're back.
			</p>
			<label class="idle">
				Away after
				<select value={info.phone_sleep_idle_min ?? 10} onchange={(e) => setIdle(Number((e.currentTarget as HTMLSelectElement).value))}>
					{#each idleChoices as m (m)}
						<option value={m}>{m === 0 ? 'never (idle doesn’t count)' : `${m} min`}</option>
					{/each}
				</select>
			</label>
			{#if sleepMsg}<p class="muted small">{sleepMsg}</p>{/if}
		</section>

		{#if publicNets.length}
			<section class="card warn">
				<h2>Phones can't use Wi-Fi</h2>
				<p>
					Windows has <b>{publicNets.map((n) => n.name).join(', ')}</b> set as a <b>Public</b> network, so it blocks Mira there:
					phones find this PC but only connect over USB.
				</p>
				<div class="row"><button class="primary" onclick={makePrivate}>Make it private</button></div>
				{#if netMsg}<p class="muted small">{netMsg}</p>{/if}
			</section>
		{/if}

		{#if vmic?.windows}
			<section class="card">
				<div class="row">
					<h2>Phone as microphone</h2>
					<span class="badge" class:off={!vmic.cables.length}>{vmic.cables.length ? 'ready' : 'not set up'}</span>
				</div>
				{#if vmic.cables.length}
					<p class="small">The phone's mic plays into <b>{vmic.cables[0]}</b>. In Discord, Zoom or OBS pick <b>CABLE Output</b> as the microphone.</p>
				{:else}
					<p class="small">Windows has no virtual microphone of its own. Mira uses VB-CABLE, a free virtual audio cable.</p>
					<div class="row"><button class="primary" onclick={installCable}>Install VB-CABLE</button></div>
				{/if}
				<p class="muted small">VB-CABLE is by VB-Audio (<a href="https://vb-cable.com" target="_blank" rel="noreferrer">vb-cable.com</a>). It's donationware: all participations are welcome.</p>
				{#if vmicMsg}<p class="muted small">{vmicMsg}</p>{/if}
			</section>
		{/if}

		<section class="card">
			<div class="row">
				<h2>Away from home</h2>
				<span class="grow"></span>
				<span class="badge" class:off={!tailnet}>{tailnet ? 'Tailscale ready' : 'not set up'}</span>
			</div>
			<p class="muted">
				With <b>Tailscale</b> (free) on this PC and the phone, the phone can reach this PC from anywhere: only through
				your own private Tailscale network, never the open internet.
			</p>
			{#if tailnet}
				<p class="small">This PC's Tailscale address: <code>{tailnet}</code></p>
				<ol class="muted small steps">
					<li>On the phone: <b>Settings → Connection → Remote over Tailscale</b>.</li>
					<li>Plug the phone in with USB once, so it learns this address.</li>
				</ol>
			{:else}
				<ol class="muted small steps">
					<li>Install Tailscale on this PC and on the phone, and sign both into the same account.</li>
					<li>Restart Mira on this PC (tray menu → Quit Mira, then open it again) so it finds its Tailscale address.</li>
				</ol>
			{/if}
		</section>
	</div>
{/if}

<style>
	.steps { margin: 8px 0 0; padding-left: 18px; }
	.steps li { margin: 3px 0; }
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
