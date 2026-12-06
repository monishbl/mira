<script lang="ts">
	import { api, type MusicService, type MusicState, type PluginEntry, type Status } from '#lib/api.js';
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

	// Every Claude Code profile (~/.claude is "default", ~/.claude-sol is
	// "sol"…) with its own state, since each has its own settings.json and a
	// profile without the hooks never asks on the phone. "outdated": Mira's
	// hooks from an older build or another mirad path; Update replaces them.
	// statusline: Mira's ("mira"), the user's own ("other", never replaced) or none.
	// mcp: what's left of Mira's old MCP server (1.15–1.16): "registered" (in
	// that profile's .claude.json) or "allowed" (only its allow rule) makes
	// the profile "outdated", and Update removes it; "none" once it's gone.
	type HookProfile = { name: string; path: string; state: 'installed' | 'outdated' | 'not installed'; statusline?: string; mcp?: string };
	let hookProfiles = $state<HookProfile[] | null>(null);
	async function loadHooks() {
		const s = await fetch('/api/claude-hooks').then((r) => r.json()).catch(() => null);
		hookProfiles = s?.profiles
			? s.profiles.map((p: Partial<HookProfile> & { installed?: boolean; outdated?: boolean }) => ({
					name: p.name ?? p.path ?? '',
					path: p.path ?? '',
					// A daemon older than the per-profile state.
					state: p.state ?? (p.outdated ? 'outdated' : p.installed ? 'installed' : 'not installed'),
					statusline: p.statusline,
					mcp: p.mcp
				}))
			: null;
	}
	onMount(loadHooks);
	// Only the old server's leftovers are worth a line ("none" or an older
	// daemon's words say nothing).
	const oldMcp = (m?: string) => m === 'registered' || m === 'allowed';
	const mcpText = (m?: string) =>
		m === 'registered'
			? "Mira's old MCP server is still registered (no longer used): Update removes it"
			: "Mira's old mcp__mira__ask allow rule is still there (no longer used): Update removes it";
	const lineText = (l?: string) =>
		l === 'mira' ? "Mira's status line" : l === 'other' ? "your own status line (kept; Mira's is not added)" : 'no status line';
	// Adds (or removes) only Mira's entries in that profile's settings.json
	// (all of them without a name); the daemon backs each file up first
	// (settings.json.mira-backup).
	async function connectClaude(on: boolean, profile?: string) {
		const q = profile ? `?profile=${encodeURIComponent(profile)}` : '';
		const r = await fetch('/api/claude-hooks' + q, { method: on ? 'POST' : 'DELETE' })
			.then((r) => r.json())
			.catch((e) => ({ error: String(e) }));
		const which = profile ? `Profile ${profile}` : 'Claude Code';
		msg = r.error
			? r.error
			: on
				? `${which} connected. New sessions ask on the phone, through Claude Code's own question box (backup saved next to settings.json).`
				: `${which} disconnected. Mira's hooks are gone; your other hooks are untouched.`;
		await loadHooks();
	}

	// "Both" types the phone's answer into Claude Code's own question box when
	// the session runs in a terminal Mira can drive (kitty with remote control,
	// tmux, WezTerm); elsewhere the phone has it for 10 s, then the same box
	// shows in the terminal. kinds: each
	// terminal type on this PC; sessions: what each recent session runs in
	// (from its hooks and status line).
	type TermKind = { kind: string; found: boolean; ready: boolean; can_enable?: boolean; config?: string | null; note: string };
	type TermSession = { session: string; title: string; cwd: string; profile: string; kind: string; drivable: boolean; label: string; note: string; age: number };
	let terms = $state<{ kinds: TermKind[]; sessions: TermSession[] } | null>(null);
	async function loadTerms() {
		terms = await fetch('/api/claude-terminals').then((r) => (r.ok ? r.json() : null)).catch(() => null);
	}
	onMount(loadTerms);
	const kindName: Record<string, string> = { kitty: 'kitty', tmux: 'tmux', wezterm: 'WezTerm' };
	// Appends two lines to kitty.conf where missing (backup first); kitty reads
	// them at start, so windows opened before keep the old setting.
	async function enableKitty() {
		if (!confirm('Add "allow_remote_control socket-only" and a listen_on socket to kitty.conf (backup saved next to it)? Kitty windows must be reopened afterwards.')) return;
		const r = await fetch('/api/claude-terminals/kitty', { method: 'POST' }).then((r) => r.json()).catch((e) => ({ error: String(e) }));
		msg = r.error
			? r.error
			: r.added?.length
				? `kitty.conf updated (${r.added.join('; ')}). ${r.note}`
				: `kitty.conf already allows it. ${r.note}`;
		await loadTerms();
	}

	// "AI questions go to": config.integrations.ai_questions = { route, profiles: { name: route } };
	// an unset route means "both", an unset profile follows the default.
	const routeNames: Record<string, string> = { both: 'Both', phone_first: 'Phone first', terminal: 'Terminal', phone: 'Phone' };
	const routeLine = (r: string) =>
		({
			both: "Both: Claude Code's own question box and the phone. In kitty, tmux or WezTerm at once (answer either; the phone's answer is typed into the box); elsewhere the phone for 10 s (touch it to answer there), then the box, while the phone shows it's answered in the terminal. Permission prompts: phone first.",
			phone_first: 'The phone for 10 s; touching the card keeps it there, 2 min per question.',
			terminal: 'Only the terminal; the phone shows a short note.',
			phone: 'The phone, 2 min per question even untouched, then the terminal.'
		})[r] ?? '';
	const routeOf = () => (ints.ai_questions?.route as string) || 'both';
	const profileRoute = (name: string) => (ints.ai_questions?.profiles?.[name] as string) ?? '';
	function setRoute(route: string, profile?: string) {
		const cur = { route: '', profiles: {} as Record<string, string>, ...(ints.ai_questions ?? {}) };
		const profiles = { ...(cur.profiles ?? {}) };
		if (profile === undefined) cur.route = route === 'both' ? '' : route;
		else if (route) profiles[profile] = route;
		else delete profiles[profile];
		const next: Record<string, unknown> = {};
		if (cur.route) next.route = cur.route;
		if (Object.keys(profiles).length) next.profiles = profiles;
		saveInt('ai_questions', Object.keys(next).length ? next : null);
	}

	// OBS & Home Assistant
	let obs = $state<{ configured: boolean; connected: boolean; scene: string; scenes: string[]; recording: boolean; streaming: boolean; paused?: boolean; virtualcam?: boolean; host?: string; port?: number } | null>(null);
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

	// Discord: the app id is saved in the config, the secret goes to the
	// PC's secrets file (the status never returns it).
	type DiscordStatus = {
		configured: boolean; client_id: string; redirect_uri: string; has_secret: boolean; signed_in: boolean;
		keys: { mute: string; deafen: string; ptt: string; leave: string };
		link: 'off' | 'not_running' | 'authorizing' | 'declined' | 'connected' | 'failed'; error: string | null;
		user: string; mute: boolean; deaf: boolean; vesktop: boolean; channel: string | null; members: number;
	};
	let discord = $state<DiscordStatus | null>(null);
	let dForm = $state({ client_id: '', client_secret: '', redirect_uri: 'http://localhost', keys: { mute: '', deafen: '', ptt: '', leave: '' } });
	let dLoaded = false;
	async function loadDiscord() {
		discord = await fetch('/api/integrations/discord').then((r) => r.json()).catch(() => null);
		if (discord && !dLoaded) {
			dLoaded = true;
			dForm = { client_id: discord.client_id, client_secret: '', redirect_uri: discord.redirect_uri, keys: { ...discord.keys } };
		}
	}
	const discordBadge = $derived(
		!discord ? 'off'
		: discord.link === 'connected' ? `connected${discord.user ? ' · ' + discord.user : ''}`
		: discord.link === 'authorizing' ? 'authorize in Discord'
		: discord.link === 'not_running' ? 'Discord not running'
		: discord.link === 'declined' ? 'not authorized'
		: discord.link === 'failed' ? 'error'
		: discord.vesktop ? 'Vesktop only' : 'off'
	);
	async function saveDiscord() {
		await post('/api/integrations/discord', { ...$state.snapshot(dForm), client_id: dForm.client_id.trim() });
		dForm.client_secret = '';
		loadDiscord();
	}
	let meeting = $state<{ app: string | null; mic: boolean; mic_any: boolean | null; windows_visible: boolean } | null>(null);
	onMount(() => {
		const tick = async () => {
			loadDiscord();
			meeting = await fetch('/api/integrations/meeting').then((r) => r.json()).catch(() => null);
		};
		tick();
		const t = setInterval(tick, 3000);
		return () => clearInterval(t);
	});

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
		{ name: 'Audio & mixer', on: status?.features.audio, how: os === 'windows' ? 'WASAPI' : os === 'macos' ? 'Core Audio' : 'PipeWire / PulseAudio' },
		{ name: 'Now playing', on: status?.features.media, how: os === 'windows' ? 'Windows media session' : os === 'macos' ? 'Apple Music and Spotify' : 'MPRIS (any player)' },
		{ name: 'Hotkeys & typing', on: true, how: os === 'windows' ? 'SendInput' : os === 'macos' ? 'Quartz events' : 'uinput virtual keyboard' },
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
	// Truck telemetry URL and Minecraft server (empty: the defaults).
	let games = $state({ ets2_url: '', minecraft: '' });
	$effect(() => {
		const g = ints.games ?? {};
		games = { ets2_url: g.ets2_url ?? '', minecraft: g.minecraft ?? '' };
	});
	function saveGames() {
		const v: Int = {};
		if (games.ets2_url.trim()) v.ets2_url = games.ets2_url.trim();
		if (games.minecraft.trim()) v.minecraft = games.minecraft.trim();
		return saveInt('games', Object.keys(v).length ? v : null);
	}
	function saveMusic() {
		const prev = ints.music ?? {};
		const v: Int = { spotify_client_id: music.spotify_client_id.trim(), spotify_refresh_token: prev.spotify_refresh_token ?? '' };
		if (music.cider) v.cider = music.cider_token.trim();
		if (music.ytmusic) v.ytmusic = music.ytmusic_token.trim();
		if (music.mpd.trim()) v.mpd = music.mpd.trim();
		return saveInt('music', v);
	}

	// Polled so "Cider found" shows up as soon as Cider starts. A fixed order
	// (and a fallback when the daemon predates this) keeps the settings rows put.
	const musicIds = ['spotify', 'cider', 'ytmusic', 'mpd'] as const;
	const musicNames: Record<string, string> = { spotify: 'Spotify', cider: 'Cider (Apple Music)', ytmusic: 'YouTube Music desktop', mpd: 'MPD' };
	let services = $state<MusicService[] | null>(null);
	let connecting = $state('');
	const svc = (id: string) => services?.find((s) => s.id === id);
	const stateLabel: Record<MusicState, string> = { connected: 'connected', found: 'found', setup: 'needs setup', absent: 'not running', closed: 'closed · token saved' };
	onMount(() => {
		const tick = async () => {
			services = await api.musicServices().catch(() => services);
		};
		tick();
		const t = setInterval(tick, 3000);
		return () => clearInterval(t);
	});
	async function connectMusic(id: string) {
		connecting = id;
		try {
			msg = (await api.musicConnect(id)).message || 'Connected.';
			setTimeout(loadFeeds, 600);
		} catch (e) {
			msg = (e as Error).message;
		}
		connecting = '';
		services = await api.musicServices().catch(() => services);
	}
</script>

<h1>Integrations</h1>
<section class="card plugins">
	<div class="row"><h2>Truck telemetry (ETS2 / ATS)</h2><span class="grow"></span><span class="badge" class:off={fstat('ets2') !== 'Driving'}>{fstat('ets2') || 'add the widget'}</span></div>
	<p class="muted">Speed, gear, fuel and the current job on the phone's “Truck telemetry” widget. Mira reads a local telemetry server once a second, only while the widget is on screen.</p>
	<ol class="muted small">
		<li>Install the <b>ets2-telemetry-server</b> (Funbit) and copy its plugin into the game's <code>bin/win_x64/plugins</code> folder (on Linux, the game must run through Proton/Wine for this plugin).</li>
		<li>Start the server; it listens on <code>http://127.0.0.1:25555</code>. Running it on another PC on your network? Put its address below.</li>
		<li>Start the game and add the “Truck telemetry” widget on the phone (Games).</li>
	</ol>
	<div class="row">
		<input class="txt" bind:value={games.ets2_url} placeholder="http://127.0.0.1:25555/api/ets2/telemetry" />
		<button class="primary" onclick={saveGames}>Save</button>
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>Minecraft server</h2><span class="grow"></span><span class="badge" class:off={!fstat('minecraft').startsWith('Online')}>{fstat('minecraft') || 'add the widget'}</span></div>
	<p class="muted">Status, version and who's online, for a server on this PC or your network (asked every 10 s while the widget is on screen).</p>
	<div class="row">
		<input class="txt" bind:value={games.minecraft} placeholder="127.0.0.1:25565" />
		<button class="primary" onclick={saveGames}>Save</button>
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>Peripheral batteries</h2><span class="grow"></span><span class="badge" class:off={!fstat('peripherals')}>{fstat('peripherals') || (os === 'linux' ? 'add the widget' : 'Linux only')}</span></div>
	<p class="muted">Mice, keyboards, headsets and controllers from UPower (Bluetooth, Logitech receivers — the same source Solaar uses) and OpenRazer when it's installed. Logitech G Hub and PowerToys are Windows-only and have no battery API, so they aren't read.</p>
</section>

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
{:else if os === 'macos'}
<section class="card plugins">
	<div class="row"><h2>Phone mic and camera on macOS</h2></div>
	<p class="muted">The phone mic needs a virtual audio cable: install BlackHole 2ch (<code>brew install blackhole-2ch</code>, or existential.audio/blackhole). Mira plays the phone mic into BlackHole's output; in Zoom, Discord, OBS… pick <b>BlackHole 2ch</b> as the microphone. Leave empty to use the first device named “BlackHole…”.</p>
	<div class="row"><input class="txt" bind:value={winMic} placeholder="output device name (optional)" />
		<button class="primary" onclick={() => saveInt('windows_mic_device', winMic.trim() || null)}>Save</button></div>
	<p class="muted small">The phone camera can't be a Mac webcam yet: that needs a signed CoreMediaIO camera extension, which Mira doesn't ship. Sending PC audio to the phone isn't available on macOS either.</p>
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
	<p class="muted">Pull requests waiting for your review and your open PRs with their checks; a toast when checks finish. Uses your <code>gh</code> login unless you paste a token (needs <code>repo</code> read). Checked every 3 minutes while a phone is connected. Pick repos for CI status under <a href="/dev">Dev</a>.</p>
	<div class="row">
		<input class="txt" type="password" bind:value={ghToken} placeholder="token (optional)" />
		<button class="primary" onclick={() => saveInt('github', { repos: (ints.github as Int | undefined)?.repos ?? [], ...(ghToken.trim() ? { token: ghToken.trim() } : {}) })}>{ints.github ? 'Save' : 'Turn on'}</button>
		{#if ints.github}<button onclick={() => saveInt('github', null)}>Turn off</button>{/if}
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>Music services · play queue</h2><span class="grow"></span><span class="badge" class:off={!ints.music}>{ints.music ? fstat('queue') || 'on' : 'off'}</span></div>
	<p class="muted">Shows “Up next” and lyrics for whatever is playing; tap a track to jump to it. Play/pause/skip already work for every player through the system media controls. Running players are found automatically.</p>
	{#each musicIds as id (id)}
		{@const s = svc(id)}
		<div class="svc">
			<div class="row">
				<b>{s?.name ?? musicNames[id]}</b>
				{#if s}<span class="badge {s.state}" class:off={s.state === 'absent' || s.state === 'closed'}>{stateLabel[s.state] ?? s.state}</span>{/if}
				<span class="muted small grow">{s?.detail ?? ''}</span>
				{#if id === 'spotify'}
					<!-- Spotify signs in through the browser (OAuth), not /api/music/connect. -->
					{#if s?.can_connect || (!s && ints.music?.spotify_client_id)}
						<a class="btn" href="/api/spotify/login">{ints.music?.spotify_refresh_token ? 'Reconnect' : 'Connect'}</a>
					{:else if s?.state === 'connected'}
						<a class="link small" href="/api/spotify/login">Reconnect</a>
					{/if}
				{:else if s?.can_connect}
					<button class="primary" disabled={connecting === id} onclick={() => connectMusic(id)}>{connecting === id ? 'Connecting…' : 'Connect'}</button>
				{/if}
			</div>
			{#if s?.state === 'setup' && s.guide.trim()}
				<ol class="small steps">{#each s.guide.split('\n').map((l) => l.trim()).filter(Boolean) as step, i (i)}<li>{step}</li>{/each}</ol>
			{/if}
			{#if id === 'spotify'}
				<label>App client id: developer.spotify.com → Create app, redirect URI <code>http://127.0.0.1:{location.port || '7700'}/api/spotify/callback</code>, Web API. Works with free accounts. Save, then Connect.
					<input type="text" bind:value={music.spotify_client_id} placeholder="client id" /></label>
			{:else if id === 'cider'}
				<div class="row"><label class="inline"><input type="checkbox" bind:checked={music.cider} /> Use Cider</label>
					{#if music.cider || s?.state === 'setup'}<input class="txt sm" type="password" bind:value={music.cider_token} oninput={() => (music.cider = true)} placeholder="API token (if Mira can't read it)" />{/if}</div>
			{:else if id === 'ytmusic'}
				<div class="row"><label class="inline"><input type="checkbox" bind:checked={music.ytmusic} /> Use the API server plugin</label>
					{#if music.ytmusic}<input class="txt sm" type="password" bind:value={music.ytmusic_token} placeholder="token (if auth is on)" />{/if}</div>
			{:else}
				<div class="row"><input class="txt sm" bind:value={music.mpd} placeholder="127.0.0.1:6600 (optional)" /></div>
			{/if}
		</div>
	{/each}
	<div class="row"><button class="primary" onclick={saveMusic}>Save</button>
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
	<p class="muted">OBS → Tools → WebSocket Server Settings: enable it, copy the password. The control gallery (OBS) then offers a scene switcher, Record, Pause recording, Go live, Virtual camera, mutes for each audio input and show / hide for the current scene's sources, all with live state.</p>
	{#if obs?.connected}
		<p class="small">Scene <b>{obs.scene}</b> · {obs.scenes.length} scenes · {obs.recording ? (obs.paused ? '❚❚ recording paused' : '● recording') : 'not recording'} · {obs.streaming ? '● live' : 'offline'} · virtual camera {obs.virtualcam ? 'on' : 'off'}</p>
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
	<div class="row"><h2>Discord</h2><span class="grow"></span>
		<span class="badge" class:off={discord?.link !== 'connected'}>{discordBadge}</span>
	</div>
	<p class="muted">Mute, deafen, push to talk, leave call and a voice widget (channel, members, who's speaking) are in the control gallery under Discord. With your own Discord application Mira talks to the Discord app on this PC directly and shows live state; the only internet call is the one-time sign-in.</p>
	<ol class="small steps">
		<li>Open <a href="https://discord.com/developers/applications" target="_blank" rel="noreferrer">discord.com/developers/applications</a> → <b>New Application</b>, name it “Mira”.</li>
		<li><b>OAuth2</b> → <b>Redirects</b> → add <code>{dForm.redirect_uri || 'http://localhost'}</code> → Save Changes.</li>
		<li><b>OAuth2</b>: copy the <b>Client ID</b>; <b>Reset Secret</b> and copy the <b>Client Secret</b>.</li>
		<li><b>App Testers</b>: add your own Discord account and accept the invite. Discord only lets testers use voice control in apps it hasn't reviewed.</li>
		<li>Paste both below and Save. With Discord open, it asks once to <b>Authorize</b> Mira. Click Authorize. After that Mira signs in silently.</li>
	</ol>
	{#if discord?.link === 'connected'}
		<p class="small">Signed in as <b>{discord.user}</b> · {discord.mute ? 'muted' : 'mic on'}{discord.deaf ? ' · deafened' : ''} · {discord.channel ? `in ${discord.channel} (${discord.members})` : 'not in a voice channel'}</p>
	{:else if discord?.link === 'failed' && discord.error}
		<p class="small err">{discord.error}</p>
	{:else if discord?.link === 'declined'}
		<p class="small">Not authorized yet. Press Connect, then Authorize in Discord.</p>
	{/if}
	<div class="row">
		<input class="txt sm" bind:value={dForm.client_id} placeholder="application (client) id" />
		<input class="txt sm" type="password" bind:value={dForm.client_secret} placeholder={discord?.has_secret ? 'client secret (saved)' : 'client secret'} />
		<input class="txt sm" bind:value={dForm.redirect_uri} placeholder="http://localhost" title="Redirect URI: the same one you added under OAuth2 → Redirects" />
		<button class="primary" onclick={saveDiscord}>Save</button>
		{#if discord?.configured && discord.link !== 'connected'}<button onclick={() => post('/api/integrations/discord/connect')}>Connect</button>{/if}
		{#if discord?.signed_in}<button onclick={() => post('/api/integrations/discord/signout')}>Sign out</button>{/if}
		{#if discord?.configured}<button onclick={() => post('/api/integrations/discord', undefined, 'DELETE')}>Remove</button>{/if}
	</div>
	<p class="muted">Without the app: <b>Vesktop</b> works with no setup ({discord?.vesktop ? 'found on this PC' : 'not running'}). Mira uses its control socket to toggle mute and deafen, push to talk and leave. Vesktop can't report state, so those tiles don't light up. Otherwise Mira presses Discord's own keybinds (Discord → Settings → Keybinds; on Linux Discord only sees them while focused):</p>
	<div class="row">
		<input class="txt xs" bind:value={dForm.keys.mute} placeholder="mute keys" title="e.g. ctrl+shift+m" />
		<input class="txt xs" bind:value={dForm.keys.deafen} placeholder="deafen keys" title="e.g. ctrl+shift+d" />
		<input class="txt xs" bind:value={dForm.keys.ptt} placeholder="push-to-talk key" title="held while the tile is held" />
		<input class="txt xs" bind:value={dForm.keys.leave} placeholder="leave keys" />
		<button onclick={saveDiscord}>Save keybinds</button>
	</div>
</section>

<section class="card plugins">
	<div class="row"><h2>Meetings (Zoom, Teams, Google Meet)</h2><span class="grow"></span>
		<span class="badge" class:off={!meeting?.app}>{meeting?.app ? `in ${meeting.app}` : 'no meeting'}</span>
	</div>
	<p class="muted">The control gallery (Meetings) has Mute, Camera, Raise hand, Leave and an “In a meeting” indicator. A tap brings the meeting window to the front, presses the app's own shortcut (Zoom Alt+A / Alt+V / Alt+Y / Alt+Q, Teams Ctrl+Shift+M / O / K / H, Meet Ctrl+D / Ctrl+E / Ctrl+Alt+H) and gives focus back. Google Meet has no leave shortcut.
		Mira spots a meeting from the window titles (“Zoom Meeting”, a Teams meeting or call window, a “Meet - …” tab that's showing) and, on Linux, which app records from the microphone. Teams' local API was retired in June 2026, so there's no live mute state from the apps.</p>
	{#if meeting && !meeting.windows_visible}
		<p class="small">Mira can't list windows on this desktop (see the Desktop page for what it needs), so meeting buttons and the indicator won't work here.</p>
	{:else if meeting}
		<p class="small">{meeting.app ? `${meeting.app} meeting` : 'No meeting'}{meeting.mic_any == null ? '' : meeting.mic || meeting.mic_any ? ' · microphone in use' : ' · microphone idle'}</p>
	{/if}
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
		waits for Mira first. So a new ask shows on the phone for 10 s; touch the card and it stays, with 2 minutes per
		step: a permission prompt or a plan, and each question of a multi-question ask (and its review) from when it comes
		up. Untouched, the terminal asks after the 10 s. When a question's time runs out, the answers already given are
		kept and Claude asks only the rest again, in the terminal (tap Open on PC to answer at the desk sooner). With no
		phone connected, the terminal asks right away. Connecting also adds Mira's status line (what the phone has, and its
		countdown) to each profile that has none of its own.
	</p>
	<p class="muted">
		"Both" always uses Claude Code's own question box (AskUserQuestion), never a second tool. In a terminal Mira can
		type into (below) the box and the phone card show at once; answer either. Anywhere else the phone has it for 10 s:
		touch the card and it stays (2 minutes per question) and your answers go straight to Claude; untouched, the box
		shows in the terminal and the card says it's being answered there until it is. Plans work the same way;
		permission prompts stay phone first. Update also removes Mira's old MCP server (<code>mirad mcp</code>) and its
		<code>mcp__mira__ask</code> allow rule where 1.15–1.16 added them.
	</p>
	<label class="inline">
		AI questions go to
		<select value={routeOf()} onchange={(e) => setRoute((e.currentTarget as HTMLSelectElement).value)}>
			{#each Object.entries(routeNames) as [k, v] (k)}<option value={k}>{v}</option>{/each}
		</select>
	</label>
	<p class="muted small">{routeLine(routeOf())} Each profile below can have its own.</p>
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
	{#if hookProfiles}
		<table class="hook-profiles">
			<tbody>
				{#each hookProfiles as p (p.path)}
					<tr>
						<td><b>{p.name}</b><br /><code class="small">{p.path}</code>{#if p.statusline}<br /><span class="muted small">{lineText(p.statusline)}</span>{/if}{#if oldMcp(p.mcp)}<br /><span class="muted small">{mcpText(p.mcp)}</span>{/if}</td>
						<td><span class="badge" class:off={p.state !== 'installed'}>{p.state}</span>{#if oldMcp(p.mcp)}<br /><span class="badge off" title={mcpText(p.mcp)}>old MCP</span>{/if}</td>
						<td>
							<select
								title={routeLine(profileRoute(p.name) || routeOf())}
								value={profileRoute(p.name)}
								onchange={(e) => setRoute((e.currentTarget as HTMLSelectElement).value, p.name)}
							>
								<option value="">Default ({routeNames[routeOf()]})</option>
								{#each Object.entries(routeNames) as [k, v] (k)}<option value={k}>{v}</option>{/each}
							</select>
							{#if profileRoute(p.name) === 'both'}<br /><span class="muted small">{routeLine('both')}</span>{/if}
						</td>
						<td class="actions">
							{#if p.state === 'not installed'}
								<button onclick={() => connectClaude(true, p.name)}>Install</button>
							{:else}
								{#if p.state === 'outdated'}<button onclick={() => connectClaude(true, p.name)}>Update</button>{/if}
								<button onclick={() => connectClaude(false, p.name)}>Remove</button>
							{/if}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
		{#if hookProfiles.length > 1 && hookProfiles.some((p) => p.state !== 'installed')}
			<button onclick={() => connectClaude(true)}>Install in every profile</button>
		{/if}
	{/if}
	{#if terms}
		<h3>Terminals for "Both"</h3>
		<p class="muted small">
			In kitty (with remote control), tmux or WezTerm, "Both" leaves Claude Code's own question box up and types the
			phone's answer into it, only into the window that asked and only while that box still waits; anywhere else the
			phone has it for 10 s, then the box shows. The status line says which ("📱 Mira · both (kitty)" or
			"📱 Mira · phone 10 s → terminal").
		</p>
		<table class="hook-profiles">
			<tbody>
				{#each terms.kinds as k (k.kind)}
					<tr>
						<td><b>{kindName[k.kind] ?? k.kind}</b>{#if k.config}<br /><code class="small">{k.config}</code>{/if}</td>
						<td><span class="badge" class:off={!k.ready}>{k.ready ? 'can be driven' : k.found ? 'off' : 'not found'}</span></td>
						<td class="muted small">{k.note}</td>
						<td class="actions">{#if k.kind === 'kitty' && k.can_enable}<button onclick={enableKitty}>Enable kitty remote control</button>{/if}</td>
					</tr>
				{/each}
			</tbody>
		</table>
		{#if terms.sessions.length}
			<table class="hook-profiles">
				<tbody>
					{#each terms.sessions as t (t.session)}
						<tr>
							<td><b>{t.title || t.cwd || t.session.slice(0, 8)}</b><br /><span class="muted small">{t.profile}{t.cwd ? ` · ${t.cwd}` : ''}</span></td>
							<td><span class="badge" class:off={!t.drivable}>{t.drivable ? kindName[t.kind] ?? t.kind : 'phone first'}</span></td>
							<td class="muted small">{t.drivable ? "the phone's answer is typed into Claude Code's box" : `${t.note || 'no terminal Mira can type into'}: the phone for 10 s, then the box`}</td>
							<td></td>
						</tr>
					{/each}
				</tbody>
			</table>
		{/if}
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
	.btn { padding: 10px 16px; border-radius: 99px; background: #fff; color: #000; text-decoration: none; font-weight: 600; font-size: 13.5px; }
	textarea.txt { resize: vertical; }
	.txt { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); min-width: 260px; }
	.inline { flex-direction: row; align-items: center; gap: 4px; }
	.sm { min-width: 160px; }
	.st { padding: 4px 0; border-bottom: 1px solid var(--line); }
	.xs { min-width: 80px; width: 90px; }
	.row { display: flex; align-items: center; gap: 8px; }
	.grow { flex: 1; }
	.plugin { border-top: 1px solid var(--line); padding: 12px 0; display: flex; flex-direction: column; gap: 6px; }
	.small { font-size: 12px; }
	.ok { color: var(--ok); }
	.err { color: var(--danger, #ff453a); }
	.hook-profiles { width: 100%; margin: 8px 0; border-collapse: collapse; }
	.hook-profiles td { padding: 6px 4px; border-top: 1px solid var(--line); vertical-align: middle; }
	.hook-profiles .actions { text-align: right; white-space: nowrap; }
	.switch { color: var(--text); font-weight: 600; }
	.svc { border-top: 1px solid var(--line); padding: 10px 0; display: flex; flex-direction: column; gap: 6px; }
	.badge.found, .badge.setup { background: transparent; border: 1px solid var(--warn); color: var(--warn); }
	.link { color: var(--link); }
	.steps { margin: 4px 0 10px; padding-left: 20px; display: flex; flex-direction: column; gap: 3px; }
	.row:has(.xs) { flex-wrap: wrap; }
	label { display: flex; flex-direction: column; gap: 4px; font-size: 13px; color: var(--muted); max-width: 420px; }
	label input { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	.item { display: flex; justify-content: space-between; align-items: center; gap: 12px; padding: 10px 0;
		border-bottom: 1px solid var(--line); }
	.item:last-child { border-bottom: 0; }
</style>
