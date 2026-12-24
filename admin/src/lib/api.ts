export type Stream = { id: string; label: string; volume: number; mute: boolean; is_default: boolean };
export type Audio = { outputs: Stream[]; inputs: Stream[]; apps: Stream[] };
export type NowPlaying = {
	player: string; title: string; artist: string; album: string; playing: boolean;
	position_ms: number | null; length_ms: number | null; can_seek: boolean; art_key: string | null;
};
export type Stats = {
	cpu_pct: number; per_core_pct: number[]; mem_used: number; mem_total: number;
	swap_used: number; swap_total: number; cpu_temp_c: number | null;
	net_rx_bps: number; net_tx_bps: number; disks: { mount: string; used: number; total: number }[];
	uptime_s: number;
};
export type LiveState = {
	audio: Audio;
	now_playing: NowPlaying | null;
	stats: Stats;
	tiles: Record<string, unknown>;
	focus: { app: string; title: string } | null;
};
export type PathInfo = { kind: string; up: boolean; active: boolean; rtt_ms: number | null };
export type Status = {
	version: string; host: string; os: string; config_path: string;
	features: Record<string, boolean>;
	sessions: { id: string; name?: string | null; active: string | null; paths: PathInfo[]; unacked: number }[];
	phone_battery?: PhoneBattery[];
};
export type PhoneBattery = { device: string; level: number; charging: boolean; connected: boolean; at: number };
export type BatteryCfg = { notify: boolean; low: number[]; full: number };
export type Action = Record<string, unknown> & { type: string };
export type TileCfg = {
	id: string; x: number; y: number; w?: number; h?: number; label?: string; icon?: string | null;
	kind: string | Record<string, unknown>; bind?: string;
	on_press?: Action; on_release?: Action; off_press?: Action;
	/** A panel's buttons and toggles (kind Panel). */
	parts?: TileCfg[];
};
export type PageCfg = { id: string; name: string; apps?: string[]; tiles: TileCfg[] };
export type LayoutCfg = { cols: number; rows: number; pages: PageCfg[] };
/** v2: one landscape grid per device form ("phone", "tablet"); tablets fall back to phone. */
export type Mode = { id: string; name: string; icon?: string | null; on: Action[]; off: Action[] };
export type Config = { version: number; layouts: Record<string, LayoutCfg>; modes?: Mode[] };

async function send(method: string, path: string, body?: unknown, extra: Record<string, string> = {}) {
	const r = await fetch(path, {
		method,
		headers: body === undefined ? extra : { 'content-type': 'application/json', ...extra },
		body: body === undefined ? undefined : JSON.stringify(body)
	});
	const data = await r.json().catch(() => ({}));
	if (!r.ok) throw new Error(data.error ?? `${r.status} ${r.statusText}`);
	return { data, headers: r.headers };
}
const req = async <T>(method: string, path: string, body?: unknown) => (await send(method, path, body)).data as T;

/** Which version of the config this is (see `saveConfig`). */
export type Rev = string;

export const api = {
	status: () => req<Status>('GET', '/api/status'),
	state: () => req<LiveState>('GET', '/api/state'),
	config: () => req<Config>('GET', '/api/config'),
	/** The config and its revision, for a `saveConfig` later on. */
	configRev: async () => {
		const r = await send('GET', '/api/config');
		return { config: r.data as Config, rev: (r.headers.get('etag') ?? '') as Rev };
	},
	/** Refused if the config changed since `rev` (an edit on a phone, another tab): an old copy never overwrites newer changes. */
	saveConfig: async (c: Config, rev: Rev) => {
		await send('PUT', '/api/config', c, rev ? { 'if-match': rev } : {});
	},
	backups: () => req<{ backups: string[] }>('GET', '/api/config/backups'),
	restore: (name: string) => req<{ ok: true }>('POST', '/api/config/restore', { name }),
	run: (a: Action) => req<{ ok: true }>('POST', '/api/run', a),
	catalog: () => req<CatalogItem[]>('GET', '/api/catalog'),
	edit: (form: string, edit: Record<string, unknown> | 'Undo' | 'Redo') => req<{ ok: true }>('POST', '/api/edit', { form, edit }),
	putTile: (form: string, tile: TileCfg) => req<{ ok: true }>('PUT', '/api/tile', { form, tile }),
	plugins: () => req<{ dir: string; plugins: PluginEntry[] }>('GET', '/api/plugins'),
	reloadPlugins: () => req<{ ok: true; loaded: number }>('POST', '/api/plugins/reload'),
	pluginSettings: (id: string, values: Record<string, string>) =>
		req<{ ok: true }>('PUT', `/api/plugins/${encodeURIComponent(id)}/settings`, values),
	pluginHosts: (id: string, hosts: string[]) => req<{ ok: true }>('PUT', `/api/plugins/${encodeURIComponent(id)}/hosts`, hosts),
	musicServices: () => req<MusicService[]>('GET', '/api/music/services'),
	musicConnect: (id: string) => req<{ ok: true; message: string }>('POST', '/api/music/connect', { id }),
	templates: () => req<Templates>('GET', '/api/templates'),
	applyTemplate: (id: string, form: string) => req<{ ok: true }>('POST', '/api/templates/apply', { id, form }),
	undoTemplate: (form: string) => req<{ ok: true }>('POST', '/api/templates/undo', { form })
};

/** Starter home screens; `backup[form]`: a template can be undone there. */
export type Templates = { templates: { id: string; name: string; about: string }[]; backup: Record<string, boolean> };

/** "found": running, not connected yet; "setup": running, needs a step in the app (see guide). */
export type MusicState = 'connected' | 'found' | 'setup' | 'absent' | 'closed';
export type MusicService = {
	id: 'cider' | 'spotify' | 'ytmusic' | 'mpd';
	name: string;
	state: MusicState;
	detail: string;
	can_connect: boolean;
	/** Newline-separated steps. */
	guide: string;
};

export type PluginManifest = {
	id: string;
	name: string;
	version: string;
	description: string;
	hosts: string[];
	actions: { id: string; name: string; icon?: string }[];
	widgets: { id: string; name: string; w: number; h: number; refresh_s: number }[];
	settings: { key: string; label: string; default: string; secret?: boolean }[];
	/** Addresses on this PC or the home network it asks for. */
	local_hosts?: string[];
};
export type PluginEntry = {
	status: { manifest: PluginManifest; dir: string; error: string | null };
	values: Record<string, string> | null;
	/** Secret settings that have a value (it's never sent here). */
	saved_secrets: string[];
	allowed_hosts: string[];
};

export type CatalogItem = { id: string; name: string; category: string; w: number; h: number; tile: TileCfg };

export const ICONS = [
	'play_pause', 'skip_previous', 'skip_next', 'mic', 'mic_off', 'volume_up', 'volume_off', 'screenshot',
	'public', 'edit', 'do_not_disturb', 'terminal', 'code', 'lock', 'power', 'folder', 'music', 'videocam',
	'home', 'light', 'keyboard', 'touchpad', 'copy', 'paste', 'undo', 'bolt',
	// App mutes: drawn as a mic, but never the PC microphone.
	'discord_mute', 'obs_mute', 'headset_off',
	// Soundboard, emergency mute, sleep timer.
	'campaign', 'stop', 'panic_mute', 'bedtime'
];

export const fmtBytes = (n: number) => {
	const u = ['B', 'KB', 'MB', 'GB', 'TB'];
	let i = 0;
	while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
	return `${n.toFixed(n < 10 && i > 0 ? 1 : 0)} ${u[i]}`;
};

export const kindName = (k: TileCfg['kind']) => (typeof k === 'string' ? k : Object.keys(k)[0]);
