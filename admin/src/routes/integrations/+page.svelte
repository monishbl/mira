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
	// World clock cities (time zone names), shown on the phones' clock.
	let cities = $state<string[]>([]);
	let cityPick = $state('');
	const zones: string[] = (Intl as unknown as { supportedValuesOf?: (k: string) => string[] }).supportedValuesOf?.('timeZone') ?? [];
	const cityName = (z: string) => z.split('/').pop()!.replaceAll('_', ' ');
	onMount(async () => {
		const c = await api.config().catch(() => null);
		cities = (c as unknown as { integrations?: { world_cities?: string[] } })?.integrations?.world_cities ?? [];
	});
	async function saveCities(next: string[]) {
		const r = await fetch('/api/world-cities', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(next) }).then((r) => r.json());
		if (r.error) msg = r.error;
		else cities = next;
	}
	function addCity() {
		const z = zones.find((x) => x === cityPick || cityName(x).toLowerCase() === cityPick.trim().toLowerCase());
		if (!z) { msg = 'Pick a city from the list.'; return; }
		if (!cities.includes(z)) saveCities([...cities, z]);
		cityPick = '';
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
	// Adds (or removes) only Mira's entries in every profile's settings.json;
	// the daemon backs each file up first (settings.json.mira-backup).
	async function connectClaude(on: boolean) {
		const r = await fetch('/api/claude-hooks', { method: on ? 'POST' : 'DELETE' })
			.then((r) => r.json())
			.catch((e) => ({ error: String(e) }));
		msg = r.error
			? r.error
			: on
				? 'Claude Code connected. New sessions ask on the phone (backup saved next to each settings.json).'
				: "Claude Code disconnected. Mira's hooks are gone; your other hooks are untouched.";
		if (!r.error) hooksInstalled = on;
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
	const planned: string[][] = [];

	// Feeds: calendars, GitHub, music queue, Twitch/YouTube, MQTT. Edited
	// straight in config.integrations.
	type Int = Record<string, any>;
	let ints = $state<Int>({});
	let feedStatus = $state<{ feeds: Record<string, { status: string; items: number }>; mqtt_connected: boolean } | null>(null);
	async function loadFeeds() {
		const c = (await api.config().catch(() => null)) as unknown as { integrations?: Int } | null;
		ints = structuredClone(c?.integrations ?? {});
		feedStatus = await fetch('/api/feeds').then((r) => r.json()).catch(() => null);
	}
	onMount(() => {
		loadFeeds();
		const t = setInterval(async () => (feedStatus = await fetch('/api/feeds').then((r) => r.json()).catch(() => feedStatus)), 4000);
		return () => clearInterval(t);
	});
	async function saveInt(key: string, value: unknown) {
		const c = (await api.config()) as unknown as Record<string, any>;
		const next = { ...(c.integrations ?? {}) };
		if (value === null || value === undefined) delete next[key];
		else next[key] = value;
		c.integrations = next;
		try {
			await api.saveConfig(c as never);
			msg = value === null ? `${key} turned off.` : `${key} saved.`;
		} catch (e) {
			msg = (e as Error).message;
		}
		setTimeout(loadFeeds, 600);
	}
	const fstat = (id: string) => feedStatus?.feeds?.[id]?.status ?? '';
	const lines = (s: string) => s.split(/[\n,]/).map((x) => x.trim()).filter(Boolean);

	let calName = $state('');
	let calUrl = $state('');
	let ghToken = $state('');
	let music = $state({ spotify_client_id: '', cider: false, cider_token: '', ytmusic: false, ytmusic_token: '', mpd: '' });
	let tw = $state({ channels: '', chat: '', client_id: '', client_secret: '' });
	let yt = $state({ channels: '', api_key: '' });
	let mq = $state({ host: '', port: 1883, username: '', password: '' });
	let winMic = $state('');
	$effect(() => {
		const m = ints.music ?? {};
		music = { spotify_client_id: m.spotify_client_id ?? '', cider: m.cider != null, cider_token: m.cider ?? '', ytmusic: m.ytmusic != null, ytmusic_token: m.ytmusic ?? '', mpd: m.mpd ?? '' };
		const t = ints.twitch ?? {};
		tw = { channels: (t.channels ?? []).join(', '), chat: t.chat ?? '', client_id: t.client_id ?? '', client_secret: t.client_secret ?? '' };
		const y = ints.youtube ?? {};
		yt = { channels: (y.channels ?? []).join('\n'), api_key: y.api_key ?? '' };
		winMic = ints.windows_mic_device ?? '';
		const q = ints.mqtt ?? {};
		mq = { host: q.host ?? '', port: q.port ?? 1883, username: q.username ?? '', password: q.password ?? '' };
	});
	function saveMusic() {
		const prev = ints.music ?? {};
		const v: Int = { spotify_client_id: music.spotify_client_id.trim(), spotify_refresh_token: prev.spotify_refresh_token ?? '' };
		if (music.cider) v.cider = music.cider_token.trim();
		if (music.ytmusic) v.ytmusic = music.ytmusic_token.trim();
		if (music.mpd.trim()) v.mpd = music.mpd.trim();
		return saveInt('music', v);
	}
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

{#if os === 'windows'}
<section class="card plugins">
	<div class="row"><h2>Phone mic on Windows</h2></div>
	<p class="muted">Windows needs a virtual audio driver for the phone mic: install VirtualDrivers/Virtual-Audio-Driver (signed). Mira plays the phone mic into its speaker; apps pick its microphone. Leave empty to use the first device named “Virtual Audio…”.</p>
	<div class="row"><input class="txt" bind:value={winMic} placeholder="output device name (optional)" />
		<button class="primary" onclick={() => saveInt('windows_mic_device', winMic.trim() || null)}>Save</button></div>
</section>
{/if}

<section class="card plugins">
	<div class="row"><h2>Calendars</h2><span class="grow"></span><span class="badge" class:off={!ints.calendars?.length}>{fstat('calendar') || 'off'}</span></div>
	<p class="muted">Paste a private iCal link. Google: calendar settings → “Secret address in iCal format”. Outlook: Settings → Calendar → Shared calendars → Publish → ICS. iCloud: share calendar → Public calendar. Phones get a reminder 5 minutes before events.</p>
	{#each ints.calendars ?? [] as c, i (c.url)}
		<div class="row st"><b class="grow">{c.name}</b><span class="muted small">{c.url.slice(0, 48)}…</span>
			<button onclick={() => saveInt('calendars', (ints.calendars as Int[]).filter((_, j) => j !== i))}>Remove</button></div>
	{/each}
	<div class="row">
		<input class="txt sm" bind:value={calName} placeholder="Name, e.g. Work" />
		<input class="txt" bind:value={calUrl} placeholder="https://… .ics or webcal://…" />
		<button class="primary" disabled={!calUrl.trim()} onclick={() => { saveInt('calendars', [...(ints.calendars ?? []), { name: calName.trim() || 'Calendar', url: calUrl.trim() }]); calName = ''; calUrl = ''; }}>Add</button>
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>GitHub</h2><span class="grow"></span><span class="badge" class:off={!ints.github}>{ints.github ? fstat('github') || 'on' : 'off'}</span></div>
	<p class="muted">Pull requests waiting for your review and your open PRs with their checks; a toast when checks finish. Uses your <code>gh</code> login unless you paste a token (needs <code>repo</code> read).</p>
	<div class="row">
		<input class="txt" type="password" bind:value={ghToken} placeholder="token (optional)" />
		<button class="primary" onclick={() => saveInt('github', ghToken.trim() ? { token: ghToken.trim() } : {})}>{ints.github ? 'Save' : 'Turn on'}</button>
		{#if ints.github}<button onclick={() => saveInt('github', null)}>Turn off</button>{/if}
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>Music services · play queue</h2><span class="grow"></span><span class="badge" class:off={!ints.music}>{ints.music ? fstat('queue') || 'on' : 'off'}</span></div>
	<p class="muted">Shows “Up next” for whatever is playing; tap a track to jump to it. Play/pause/skip already work for every player through the system media controls.</p>
	<label>Spotify app client id — developer.spotify.com → Create app, redirect URI <code>http://127.0.0.1:7700/api/spotify/callback</code>, Web API. Works with free accounts.
		<input type="text" bind:value={music.spotify_client_id} placeholder="client id" /></label>
	<div class="row">
		{#if ints.music?.spotify_client_id}
			<a class="btn" href="/api/spotify/login">{ints.music?.spotify_refresh_token ? 'Reconnect Spotify' : 'Connect Spotify'}</a>
			{#if ints.music?.spotify_refresh_token}<span class="ok small">Spotify connected</span>{/if}
		{/if}
	</div>
	<div class="row"><label class="inline"><input type="checkbox" bind:checked={music.cider} /> Cider (Apple Music)</label>
		{#if music.cider}<input class="txt sm" type="password" bind:value={music.cider_token} placeholder="API token (if enabled)" />{/if}</div>
	<div class="row"><label class="inline"><input type="checkbox" bind:checked={music.ytmusic} /> YouTube Music desktop (API server plugin)</label>
		{#if music.ytmusic}<input class="txt sm" type="password" bind:value={music.ytmusic_token} placeholder="token (if auth is on)" />{/if}</div>
	<div class="row"><input class="txt sm" bind:value={music.mpd} placeholder="MPD 127.0.0.1:6600 (optional)" />
		<button class="primary" onclick={saveMusic}>Save</button>
		{#if ints.music}<button onclick={() => saveInt('music', null)}>Turn off</button>{/if}</div>
</section>

<section class="card plugins">
	<div class="row"><h2>Twitch</h2><span class="grow"></span><span class="badge" class:off={!ints.twitch}>{ints.twitch ? fstat('twitch') || 'on' : 'off'}</span></div>
	<p class="muted">Chat needs no account. Live status and viewers need a free app from dev.twitch.tv/console (client id + secret). A toast when a channel goes live.</p>
	<div class="row"><input class="txt" bind:value={tw.channels} placeholder="channels, comma separated" />
		<input class="txt sm" bind:value={tw.chat} placeholder="chat channel (default: first)" /></div>
	<div class="row"><input class="txt sm" bind:value={tw.client_id} placeholder="client id (optional)" />
		<input class="txt sm" type="password" bind:value={tw.client_secret} placeholder="client secret" />
		<button class="primary" disabled={!tw.channels.trim()} onclick={() => saveInt('twitch', { channels: lines(tw.channels), chat: tw.chat.trim(), client_id: tw.client_id.trim(), client_secret: tw.client_secret.trim() })}>Save</button>
		{#if ints.twitch}<button onclick={() => saveInt('twitch', null)}>Turn off</button>{/if}</div>
</section>

<section class="card plugins">
	<div class="row"><h2>YouTube</h2><span class="grow"></span><span class="badge" class:off={!ints.youtube}>{ints.youtube ? fstat('youtube') || 'on' : 'off'}</span></div>
	<p class="muted">Latest uploads from channels' public feeds (no key). Add a free YouTube Data API key for live status and viewer counts. Channel ids start with UC (channel page → Share → Copy channel ID).</p>
	<div class="row"><textarea class="txt" rows="2" bind:value={yt.channels} placeholder="UC… one per line"></textarea>
		<input class="txt sm" type="password" bind:value={yt.api_key} placeholder="API key (optional)" />
		<button class="primary" disabled={!yt.channels.trim()} onclick={() => saveInt('youtube', { channels: lines(yt.channels), api_key: yt.api_key.trim() })}>Save</button>
		{#if ints.youtube}<button onclick={() => saveInt('youtube', null)}>Turn off</button>{/if}</div>
</section>

<section class="card plugins">
	<div class="row"><h2>MQTT</h2><span class="grow"></span><span class="badge" class:off={!feedStatus?.mqtt_connected}>{ints.mqtt ? (feedStatus?.mqtt_connected ? 'connected' : 'not reachable') : 'off'}</span></div>
	<p class="muted">Buttons and rules can publish (action “MQTT publish”); bind a tile to <code>mqtt:&lt;topic&gt;</code> to show its value (ON/OFF lights toggles, numbers fill sliders); rules can trigger on topics (<code>+</code>/<code>#</code> wildcards).</p>
	<div class="row"><input class="txt sm" bind:value={mq.host} placeholder="broker host" />
		<input class="txt xs" type="number" bind:value={mq.port} />
		<input class="txt sm" bind:value={mq.username} placeholder="user (optional)" />
		<input class="txt sm" type="password" bind:value={mq.password} placeholder="password" />
		<button class="primary" disabled={!mq.host.trim()} onclick={() => saveInt('mqtt', { ...$state.snapshot(mq), host: mq.host.trim() })}>Save</button>
		{#if ints.mqtt}<button onclick={() => saveInt('mqtt', null)}>Remove</button>{/if}</div>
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
		Connect Claude Code to answer its permission prompts, questions and plans on the phone; it also makes
		"needs your permission" instant and exact. While the phone shows an ask, the terminal can't: Claude Code
		waits for Mira first ("running … hook"). So the PC waits 20 seconds for someone to touch the phone and then hands
		the ask back to the terminal; once the phone is touched it waits up to 2 minutes (tap Open on PC to answer at the
		desk sooner). With no phone connected, the terminal asks right away.
	</p>
	<label class="inline quota">
		<input type="checkbox" checked={!!ints.claude_quota} onchange={(e) => saveInt('claude_quota', (e.currentTarget as HTMLInputElement).checked || null)} />
		Show live subscription limits (5-hour and weekly %)
	</label>
	<p class="muted small">
		Off by default. When on, Mira reads each Claude Code login's current access token (<code>~/.claude*/.credentials.json</code>)
		every 5 minutes and sends it only to Anthropic's usage endpoint (api.anthropic.com), the same request Claude Code's
		<code>/usage</code> makes. It never refreshes or stores the token. Without it, the AI screen shows estimates from local logs.
		{#if feedStatus && ints.claude_quota}<br />{/if}
	</p>
	{#if hooksInstalled}
		<div class="row"><p class="ok">Claude Code connected.</p><button onclick={() => connectClaude(false)}>Disconnect</button></div>
	{:else if hooksInstalled === false}
		<button onclick={() => connectClaude(true)}>Connect Claude Code</button>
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
	<div class="row"><h2>World clock</h2><span class="grow"></span><span class="badge" class:off={!cities.length}>{cities.length || 'off'}</span></div>
	<p class="muted">Cities on the phones' clock. Changes from a phone show up here too.</p>
	{#each cities as z, i (z)}
		<div class="row">
			<span>{cityName(z)}</span><span class="muted">{z}</span><span class="grow"></span>
			<button disabled={i === 0} onclick={() => saveCities([...cities.slice(0, i - 1), z, cities[i - 1], ...cities.slice(i + 1)])}>↑</button>
			<button onclick={() => saveCities(cities.filter((x) => x !== z))}>Remove</button>
		</div>
	{/each}
	<div class="row">
		<input class="txt" type="text" list="tz-list" placeholder="Add a city, e.g. Tokyo" bind:value={cityPick} onkeydown={(e) => e.key === 'Enter' && addCity()} />
		<datalist id="tz-list">{#each zones as z (z)}<option value={z}>{cityName(z)}</option>{/each}</datalist>
		<button class="primary" onclick={addCity} disabled={!cityPick.trim()}>Add</button>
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
	<section class="card" class:hidden={planned.length === 0}>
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
	.hidden { display: none; }
	.quota { margin: 8px 0 2px; color: var(--text); }
	.btn { padding: 6px 12px; border-radius: 8px; background: var(--accent, #9b8cff); color: #000; text-decoration: none; font-weight: 600; }
	textarea.txt { resize: vertical; }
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
