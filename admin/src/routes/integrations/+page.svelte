<script lang="ts">
	import { api, type PluginEntry, type Status } from '#lib/api.js';
	import { onMount } from 'svelte';

	let status = $state<Status | null>(null);
	let plugins = $state<PluginEntry[]>([]);
	let pluginDir = $state('');
	let msg = $state('');
	async function loadPlugins() {
		const r = await api.plugins().catch(() => null);
		if (r) {
			plugins = r.plugins;
			pluginDir = r.dir;
		}
	}
	onMount(async () => {
		status = await api.status().catch(() => null);
		loadPlugins();
	});
	async function reload() {
		const r = await api.reloadPlugins();
		msg = `Reloaded: ${r.loaded} plugin(s).`;
		loadPlugins();
	}
	let weatherPlace = $state('');
	let weatherF = $state(false);
	let weatherNow = $state<string | null>(null);
	async function loadWeather() {
		const c = await api.config().catch(() => null);
		const w = (c as unknown as { integrations?: { weather?: { place: string; fahrenheit: boolean } } })?.integrations?.weather;
		weatherNow = w?.place ?? null;
		weatherF = w?.fahrenheit ?? false;
	}
	onMount(loadWeather);
	async function setWeather() {
		const r = await fetch('/api/integrations/weather', {
			method: 'POST',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify({ place: weatherPlace, fahrenheit: weatherF })
		}).then((r) => r.json());
		msg = r.error ? r.error : `Weather set to ${r.place}.`;
		loadWeather();
	}
	async function clearWeather() {
		await fetch('/api/integrations/weather', { method: 'DELETE' });
		msg = 'Weather turned off.';
		loadWeather();
	}

	let hooksInstalled = $state<boolean | null>(null);
	onMount(async () => {
		hooksInstalled = (await fetch('/api/claude-hooks').then((r) => r.json()).catch(() => ({ installed: null }))).installed;
	});
	async function installHooks() {
		if (!confirm('Add Mira hooks to ~/.claude/settings.json? A backup is saved next to it. Claude Code then reports permission prompts to Mira instantly.')) return;
		const r = await fetch('/api/claude-hooks', { method: 'POST' }).then((r) => r.json());
		msg = r.error ? r.error : 'Hooks installed. New Claude Code sessions report to Mira.';
		hooksInstalled = !r.error;
	}

	// OBS & Home Assistant
	let obs = $state<{ configured: boolean; connected: boolean; scene: string; scenes: string[]; recording: boolean; streaming: boolean; host?: string; port?: number } | null>(null);
	let obsForm = $state({ host: '127.0.0.1', port: 4455, password: '' });
	let ha = $state<{ configured: boolean; url?: string; entities: number } | null>(null);
	let haForm = $state({ url: 'http://homeassistant.local:8123', token: '' });
	async function loadInt() {
		obs = await fetch('/api/integrations/obs').then((r) => r.json()).catch(() => null);
		ha = await fetch('/api/integrations/home-assistant').then((r) => r.json()).catch(() => null);
		if (obs?.host) obsForm.host = obs.host;
		if (obs?.port) obsForm.port = obs.port;
		if (ha?.url) haForm.url = ha.url;
	}
	onMount(() => {
		loadInt();
		const t = setInterval(loadInt, 3000);
		return () => clearInterval(t);
	});
	async function post(path: string, body?: unknown, method = 'POST') {
		const r = await fetch(path, {
			method,
			headers: body ? { 'content-type': 'application/json' } : {},
			body: body ? JSON.stringify(body) : undefined
		}).then((r) => r.json());
		msg = r.error ? r.error : 'Saved.';
		loadInt();
	}

	// Radio
	type Station = { name: string; url: string };
	let stations = $state<Station[]>([]);
	let playing = $state<string | null>(null);
	let rq = $state('');
	let results = $state<(Station & { country: string; bitrate: number })[]>([]);
	async function loadRadio() {
		const r = await fetch('/api/radio').then((r) => r.json()).catch(() => null);
		if (r) {
			stations = r.stations;
			playing = r.playing;
		}
	}
	onMount(() => {
		loadRadio();
		const t = setInterval(loadRadio, 3000);
		return () => clearInterval(t);
	});
	async function searchRadio() {
		const r = await fetch(`/api/radio/search?q=${encodeURIComponent(rq)}`).then((r) => r.json());
		results = Array.isArray(r) ? r : [];
		if (!Array.isArray(r)) msg = r.error ?? 'Search failed';
	}
	async function saveStations(next: Station[]) {
		await fetch('/api/radio', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(next) });
		loadRadio();
	}
	const playStation = (name: string | null) =>
		api.run({ type: 'radio', station: name } as never).then(loadRadio).catch((e) => (msg = e.message));

	let notifyOn = $state(true);
	onMount(async () => {
		const c = (await api.config().catch(() => null)) as unknown as { integrations?: { notifications?: boolean } } | null;
		notifyOn = c?.integrations?.notifications !== false;
	});
	async function setNotify(on: boolean) {
		const c = (await api.config()) as unknown as Record<string, any>;
		c.integrations = { ...(c.integrations ?? {}), notifications: on };
		await api.saveConfig(c as never);
		notifyOn = on;
		msg = on ? 'PC notifications will show on phones.' : 'PC notifications stay on the PC.';
	}

	async function saveSettings(p: PluginEntry) {
		await api.pluginSettings(p.status.manifest.id, $state.snapshot(p.values) ?? {});
		msg = `Saved settings for ${p.status.manifest.name}.`;
	}

	const os = $derived(status?.os ?? '');
	const builtin = $derived([
		{ name: 'Audio & mixer', on: status?.features.audio, how: os === 'windows' ? 'WASAPI' : 'PipeWire / PulseAudio' },
		{ name: 'Now playing', on: status?.features.media, how: os === 'windows' ? 'Windows media session' : 'MPRIS (any player)' },
		{ name: 'Hotkeys & typing', on: true, how: os === 'windows' ? 'SendInput' : 'uinput virtual keyboard' },
		{ name: 'Launch apps & URLs', on: true, how: 'system handler' },
		{ name: 'System stats', on: true, how: 'CPU, memory, disks, network, temps' }
	]);
	const planned = [
		['Spotify', 'playlists, queue (works on free)', 'later'],
		['Cider', 'Apple Music queue via local RPC', 'later'],
		['YouTube Music', 'th-ch desktop app API', 'later'],
	];
</script>

<h1>Integrations</h1>
<section class="card plugins">
	<div class="row"><h2>Internet radio</h2><span class="grow"></span>
		{#if playing}<span class="badge">▶ {playing}</span><button onclick={() => playStation(null)}>Stop</button>{/if}
	</div>
	<p class="muted">Plays on this PC with mpv. Stations appear in the control gallery (Radio). Search by radio-browser.info.</p>
	{#each stations as s, i (s.name)}
		<div class="row st">
			<b class="grow">{s.name}</b>
			<button onclick={() => playStation(s.name)}>{playing === s.name ? 'Stop' : 'Play'}</button>
			<button onclick={() => saveStations(stations.filter((_, j) => j !== i))}>Remove</button>
		</div>
	{/each}
	<div class="row">
		<input class="txt" bind:value={rq} placeholder="Search stations, e.g. lofi, BBC, jazz" onkeydown={(e) => e.key === 'Enter' && searchRadio()} />
		<button onclick={searchRadio} disabled={!rq.trim()}>Search</button>
	</div>
	{#each results as r (r.url)}
		<div class="row st">
			<span class="grow">{r.name} <span class="muted small">{r.country} · {r.bitrate || '?'} kbps</span></span>
			<button disabled={stations.some((s) => s.url === r.url)} onclick={() => saveStations([...stations, { name: r.name, url: r.url }])}>Add</button>
		</div>
	{/each}
</section>

<section class="card plugins">
	<div class="row"><h2>OBS Studio</h2><span class="grow"></span>
		<span class="badge" class:off={!obs?.connected}>{obs?.connected ? 'connected' : obs?.configured ? 'not reachable' : 'off'}</span>
	</div>
	<p class="muted">OBS → Tools → WebSocket Server Settings: enable it, copy the password. Scenes, Record, Go live and mic mutes then appear in the control gallery.</p>
	{#if obs?.connected}
		<p class="small">Scene <b>{obs.scene}</b> · {obs.scenes.length} scenes · {obs.recording ? '● recording' : 'not recording'} · {obs.streaming ? '● live' : 'offline'}</p>
	{/if}
	<div class="row">
		<input class="txt sm" bind:value={obsForm.host} placeholder="host" />
		<input class="txt xs" type="number" bind:value={obsForm.port} />
		<input class="txt sm" type="password" bind:value={obsForm.password} placeholder="password" />
		<button class="primary" onclick={() => post('/api/integrations/obs', $state.snapshot(obsForm))}>Save</button>
		{#if obs?.configured}<button onclick={() => post('/api/integrations/obs', undefined, 'DELETE')}>Remove</button>{/if}
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>Home Assistant</h2><span class="grow"></span>
		<span class="badge" class:off={!ha?.configured}>{ha?.configured ? `${ha.entities} entities` : 'off'}</span>
	</div>
	<p class="muted">Profile → Security → Long-lived access tokens. Lights, switches, scenes and scripts then appear in the control gallery and show their state.</p>
	<div class="row">
		<input class="txt" bind:value={haForm.url} placeholder="http://homeassistant.local:8123" />
		<input class="txt sm" type="password" bind:value={haForm.token} placeholder="token" />
		<button class="primary" onclick={() => post('/api/integrations/home-assistant', $state.snapshot(haForm))}>Connect</button>
		{#if ha?.configured}<button onclick={() => post('/api/integrations/home-assistant', undefined, 'DELETE')}>Remove</button>{/if}
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>AI sessions (Claude Code)</h2><span class="grow"></span><span class="badge">on</span></div>
	<p class="muted">
		Reads Claude Code's local session logs: what each session is doing, whether it waits for you, tokens used.
		Optional hooks make "needs your permission" instant and exact.
	</p>
	{#if hooksInstalled}
		<p class="ok">Claude Code hooks installed.</p>
	{:else if hooksInstalled === false}
		<button onclick={installHooks}>Install Claude Code hooks</button>
	{/if}
</section>

<section class="card plugins">
	<div class="row"><h2>PC notifications on phones</h2><span class="grow"></span>
		<label class="inline"><input type="checkbox" checked={notifyOn} onchange={(e) => setNotify((e.currentTarget as HTMLInputElement).checked)} /> Mirror</label>
	</div>
	<p class="muted">Desktop notifications (Linux) show as a banner on connected phones and in the Notifications tile.</p>
</section>

<section class="card plugins">
	<div class="row"><h2>Weather</h2><span class="grow"></span><span class="badge" class:off={!weatherNow}>{weatherNow ? 'on' : 'off'}</span></div>
	<p class="muted">Open-Meteo, free and keyless. Only the place you set is sent to it.{weatherNow ? ` Now: ${weatherNow}.` : ''}</p>
	<div class="row">
		<input class="txt" type="text" placeholder="City, e.g. Bengaluru" bind:value={weatherPlace} />
		<label class="inline"><input type="checkbox" bind:checked={weatherF} /> °F</label>
		<button class="primary" onclick={setWeather} disabled={!weatherPlace.trim()}>Set</button>
		{#if weatherNow}<button onclick={clearWeather}>Turn off</button>{/if}
	</div>
</section>

<section class="card plugins">
	<div class="row">
		<h2>Plugins</h2>
		<span class="grow"></span>
		<button onclick={reload}>↻ Reload plugins</button>
	</div>
	{#if msg}<p class="ok">{msg}</p>{/if}
	<p class="muted">
		Sandboxed WASM plugins (Extism). Drop a folder with <code>mira-plugin.json</code> + <code>plugin.wasm</code> into
		<code>{pluginDir}</code> and reload. Their widgets and actions appear in the control gallery. Example:
		<code>plugins/github-repo</code> in the repo.
	</p>
	{#if plugins.length === 0}<p class="muted">No plugins installed.</p>{/if}
	{#each plugins as p (p.status.manifest.id)}
		{@const m = p.status.manifest}
		<div class="plugin">
			<div class="row">
				<b>{m.name}</b><span class="muted">{m.version}</span>
				<span class="grow"></span>
				<span class="badge" class:off={!!p.status.error}>{p.status.error ? 'failed' : 'loaded'}</span>
			</div>
			{#if p.status.error}<p class="error">{p.status.error}</p>{/if}
			{#if m.description}<p class="muted">{m.description}</p>{/if}
			<p class="muted small">
				Network: {m.hosts.length ? m.hosts.join(', ') : 'none'} ·
				{m.widgets.length} widget(s) · {m.actions.length} action(s)
			</p>
			{#if p.values && m.settings.length}
				{#each m.settings as st (st.key)}
					<label>{st.label}<input type="text" bind:value={p.values[st.key]} placeholder={st.default} /></label>
				{/each}
				<button class="primary" onclick={() => saveSettings(p)}>Save settings</button>
			{/if}
		</div>
	{/each}
</section>

<div class="grid">
	<section class="card">
		<h2>Built in</h2>
		{#each builtin as b (b.name)}
			<div class="item">
				<div><b>{b.name}</b><div class="muted">{b.how}</div></div>
				<span class="badge" class:off={!b.on}>{b.on ? 'active' : 'unavailable'}</span>
			</div>
		{/each}
	</section>
	<section class="card">
		<h2>Coming</h2>
		{#each planned as [name, desc, when] (name)}
			<div class="item">
				<div><b>{name}</b><div class="muted">{desc}</div></div>
				<span class="badge off">{when}</span>
			</div>
		{/each}
	</section>
</div>

<style>
	.plugins { margin-bottom: 16px; }
	.txt { font: inherit; padding: 7px 9px; border-radius: 8px; border: 1px solid var(--line); background: var(--bg); color: var(--text); min-width: 260px; }
	.inline { flex-direction: row; align-items: center; gap: 4px; }
	.sm { min-width: 160px; }
	.st { padding: 4px 0; border-bottom: 1px solid var(--line); }
	.xs { min-width: 80px; width: 90px; }
	.row { display: flex; align-items: center; gap: 8px; }
	.grow { flex: 1; }
	.plugin { border-top: 1px solid var(--line); padding: 12px 0; display: flex; flex-direction: column; gap: 6px; }
	.small { font-size: 12px; }
	.ok { color: var(--ok); }
	label { display: flex; flex-direction: column; gap: 4px; font-size: 13px; color: var(--muted); max-width: 420px; }
	label input { font: inherit; padding: 7px 9px; border-radius: 8px; border: 1px solid var(--line); background: var(--bg); color: var(--text); }
	.item { display: flex; justify-content: space-between; align-items: center; gap: 12px; padding: 10px 0;
		border-bottom: 1px solid var(--line); }
	.item:last-child { border-bottom: 0; }
</style>
