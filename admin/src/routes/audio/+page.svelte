<script lang="ts">
	import { onMount } from 'svelte';
	import { api } from '#lib/api.js';
	import { comboFromEvent } from '#lib/keys.js';

	type Clip = { id: string; name: string; file: string; volume: number; hotkey?: string };
	type Ducking = { level: number; meeting: boolean; discord_speaking: boolean; discord_call: boolean; apps?: string[] };
	type SoundCfg = { clips?: Clip[]; to_mic?: boolean; ducking?: Ducking | null };
	type SoundState = { playing: string[]; panic: boolean; sleep_until: number | null; ducked: boolean; mic_ready: boolean };
	type SoundInfo = {
		config: SoundCfg;
		state: SoundState;
		dir: string;
		missing: string[];
		missing_tools: string[];
		mic_label: string;
		hyprland: boolean;
		hotkeys: string[];
	};

	let info = $state<SoundInfo | null>(null);
	let clips = $state<Clip[]>([]);
	let toMic = $state(true);
	let duck = $state<Ducking>({ level: 0.3, meeting: true, discord_speaking: true, discord_call: false, apps: [] });
	let duckOn = $state(false);
	let duckApps = $state('');
	let msg = $state('');
	let err = $state('');
	let dirty = $state(false);
	let sleepMin = $state(30);
	let sleepSuspend = $state(false);

	async function load() {
		const r = await fetch('/api/sound').then((r) => r.json()).catch(() => null);
		if (!r) return;
		info = r;
		if (!dirty) {
			clips = (r.config.clips ?? []).map((c: Clip) => ({ ...c, hotkey: c.hotkey ?? '' }));
			toMic = r.config.to_mic ?? true;
			duckOn = !!r.config.ducking;
			if (r.config.ducking) duck = { apps: [], ...r.config.ducking };
			duckApps = (duck.apps ?? []).join(', ');
		}
	}
	onMount(() => {
		load();
		// Playing / panic / sleep state while the page is open.
		const t = setInterval(load, 3000);
		return () => clearInterval(t);
	});

	function slug(s: string) {
		const base = s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 40) || 'clip';
		let id = base;
		for (let n = 2; clips.some((c) => c.id === id); n++) id = `${base}-${n}`;
		return id;
	}

	async function upload(e: Event) {
		const input = e.currentTarget as HTMLInputElement;
		err = '';
		for (const f of Array.from(input.files ?? [])) {
			const r = await fetch(`/api/sound/upload?name=${encodeURIComponent(f.name)}`, {
				method: 'POST',
				headers: { 'content-type': 'application/octet-stream' },
				body: f
			});
			const j = await r.json().catch(() => ({}));
			if (!r.ok) {
				err = j.error ?? `${r.status}`;
				continue;
			}
			const name = f.name.replace(/\.[^.]+$/, '');
			clips = [...clips, { id: slug(name), name, file: j.file, volume: 1, hotkey: '' }];
			dirty = true;
		}
		input.value = '';
	}

	function addPath() {
		clips = [...clips, { id: slug('clip'), name: 'New clip', file: '', volume: 1, hotkey: '' }];
		dirty = true;
	}

	async function save() {
		err = msg = '';
		const cfg: SoundCfg = {
			clips: clips.map((c) => ({ ...c, name: c.name.trim(), file: c.file.trim(), hotkey: (c.hotkey ?? '').trim() })),
			to_mic: toMic,
			ducking: duckOn
				? { ...duck, apps: duckApps.split(',').map((s) => s.trim()).filter(Boolean) }
				: null
		};
		const r = await fetch('/api/sound', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(cfg) });
		const j = await r.json().catch(() => ({}));
		if (!r.ok) {
			err = j.error ?? `${r.status}`;
			return;
		}
		dirty = false;
		msg = 'Saved. Clips are in the phone gallery under Audio.';
		await load();
	}

	const run = (a: Record<string, unknown>) =>
		api.run(a as never).then(load).catch((e) => (err = e.message));

	async function makeMic() {
		err = '';
		const r = await fetch('/api/sound/mic', { method: 'POST' });
		const j = await r.json().catch(() => ({}));
		if (!r.ok) err = j.error ?? `${r.status}`;
		await load();
	}

	let recording = $state<number | null>(null);
	function record(e: KeyboardEvent) {
		if (recording === null) return;
		e.preventDefault();
		const c = comboFromEvent(e);
		if (c) {
			clips[recording].hotkey = c;
			recording = null;
			dirty = true;
		}
	}

	const sleepLeft = $derived(
		info?.state.sleep_until ? Math.max(0, Math.round((info.state.sleep_until - Date.now() / 1000) / 60)) : null
	);
</script>

<svelte:window onkeydown={record} />

<h1>Audio</h1>

{#if info?.missing_tools?.length}
	<p class="err">Missing on this PC: {info.missing_tools.join(', ')} (PipeWire tools; ffmpeg plays MP3 and other formats).</p>
{/if}
{#if err}<p class="err">{err}</p>{/if}
{#if msg}<p class="ok">{msg}</p>{/if}

<section class="card">
	<div class="row">
		<h2>Soundboard</h2>
		<span class="grow"></span>
		{#if info?.state.playing.length}<button onclick={() => run({ type: 'sound_stop' })}>■ Stop all</button>{/if}
	</div>
	<p class="muted">
		Clips play on your speakers and, so a call hears them, into the microphone
		<b>{info?.mic_label ?? 'Mira Mic (soundboard)'}</b>: your real mic mixed with the clips. In Discord
		(Settings → Voice &amp; Video → Input device), Zoom or OBS, pick that microphone. It's created the first
		time a clip plays (or with the button) and removed when Mira stops.
	</p>
	<div class="row">
		<span class="badge" class:off={!info?.state.mic_ready}>{info?.state.mic_ready ? 'mic ready' : 'mic not created yet'}</span>
		{#if !info?.state.mic_ready}<button onclick={makeMic}>Create the mic now</button>{/if}
		<label class="inline"><input type="checkbox" bind:checked={toMic} onchange={() => (dirty = true)} /> also play clips into the mic</label>
	</div>

	{#each clips as c, i (i)}
		<div class="clip">
			<div class="row">
				<input class="txt name" bind:value={c.name} oninput={() => (dirty = true)} placeholder="Name" />
				<button disabled={dirty || !c.file} title={dirty ? 'Save first' : ''} onclick={() => run({ type: 'sound', clip: c.id })}>
					{info?.state.playing.includes(c.id) ? '■ Stop' : '▶ Play'}
				</button>
				<button onclick={() => { clips = clips.filter((_, j) => j !== i); dirty = true; }}>Remove</button>
			</div>
			<div class="row wrap">
				<input class="txt grow" bind:value={c.file} oninput={() => (dirty = true)} placeholder="/path/to/sound.mp3" />
				{#if info?.missing.includes(c.id)}<span class="err small">file not found</span>{/if}
			</div>
			<div class="row wrap">
				<span class="muted small">Volume</span>
				<input type="range" min="0" max="1.5" step="0.05" bind:value={c.volume} oninput={() => (dirty = true)} />
				<span class="small">{Math.round(c.volume * 100)}%</span>
				<span class="muted small">PC hotkey</span>
				<input class="txt hk" bind:value={c.hotkey} oninput={() => (dirty = true)} placeholder={info?.hyprland ? 'none' : 'Hyprland only'} disabled={!info?.hyprland} />
				<button disabled={!info?.hyprland} class:primary={recording === i} onclick={() => (recording = recording === i ? null : i)}>
					{recording === i ? 'Press keys…' : '⏺ Record'}
				</button>
				{#if c.hotkey && !dirty && info?.hyprland && !info.hotkeys.includes(c.id)}
					<span class="err small">not bound (already used in Hyprland?)</span>
				{/if}
			</div>
		</div>
	{/each}

	<div class="row">
		<label class="file">＋ Upload sounds<input type="file" accept="audio/*,.mp3,.wav,.ogg,.flac,.opus,.m4a" multiple onchange={upload} /></label>
		<button onclick={addPath}>＋ A file on this PC</button>
		<span class="grow"></span>
		<span class="muted small">Uploads go to {info?.dir ?? '…'}</span>
	</div>
</section>

<section class="card">
	<div class="row">
		<h2>Ducking</h2>
		<span class="grow"></span>
		<span class="badge" class:off={!info?.state.ducked}>{info?.state.ducked ? 'ducked now' : duckOn ? 'on' : 'off'}</span>
	</div>
	<p class="muted">During calls, other apps (music, videos) drop to a share of their volume and come back after.</p>
	<label class="inline"><input type="checkbox" bind:checked={duckOn} onchange={() => (dirty = true)} /> Lower other apps during calls</label>
	{#if duckOn}
		<div class="row wrap">
			<span class="muted small">Lower to</span>
			<input type="range" min="0" max="1" step="0.05" bind:value={duck.level} oninput={() => (dirty = true)} />
			<span class="small">{Math.round(duck.level * 100)}%</span>
		</div>
		<label class="inline"><input type="checkbox" bind:checked={duck.meeting} onchange={() => (dirty = true)} /> while a Zoom / Teams / Meet call is on</label>
		<label class="inline"><input type="checkbox" bind:checked={duck.discord_speaking} onchange={() => (dirty = true)} /> while someone speaks in Discord voice (needs Discord connected under Integrations)</label>
		<label class="inline"><input type="checkbox" bind:checked={duck.discord_call} onchange={() => (dirty = true)} /> the whole time I'm in a Discord voice channel</label>
		<div class="row wrap">
			<span class="muted small">Only these apps</span>
			<input class="txt grow" bind:value={duckApps} oninput={() => (dirty = true)} placeholder="empty = every app except the call (e.g. Spotify, Firefox)" />
		</div>
	{/if}
</section>

<div class="row save">
	<button class="primary" disabled={!dirty} onclick={save}>Save</button>
	{#if dirty}<span class="muted small">Unsaved changes</span>{/if}
</div>

<section class="card">
	<div class="row"><h2>Emergency mute</h2><span class="grow"></span>
		<span class="badge" class:off={!info?.state.panic}>{info?.state.panic ? 'everything muted' : 'off'}</span>
		<button onclick={() => run({ type: 'panic_mute' })}>{info?.state.panic ? 'Restore' : 'Mute everything'}</button>
	</div>
	<p class="muted">
		Mutes every microphone and output, stops the soundboard and deafens Discord (when connected). Again puts back
		exactly what it changed. Phone: gallery → Audio → “Mute everything”.
	</p>
</section>

<section class="card">
	<div class="row"><h2>Sleep timer</h2><span class="grow"></span>
		<span class="badge" class:off={sleepLeft === null}>{sleepLeft === null ? 'off' : `${sleepLeft} min left`}</span>
	</div>
	<p class="muted">Fades the music out, pauses it, puts the volumes back, and can suspend the PC. Phone: gallery → Audio → Sleep timer (tap again to cancel).</p>
	<div class="row">
		{#if sleepLeft === null}
			<input class="txt xs" type="number" min="1" max="1440" bind:value={sleepMin} /> <span class="muted small">minutes</span>
			<label class="inline"><input type="checkbox" bind:checked={sleepSuspend} /> then suspend</label>
			<button onclick={() => run({ type: 'sleep_timer', minutes: Number(sleepMin), suspend: sleepSuspend })}>Start</button>
		{:else}
			<button onclick={() => run({ type: 'sleep_timer', minutes: 0 })}>Cancel</button>
		{/if}
	</div>
</section>

<section class="card">
	<div class="row"><h2>App outputs</h2></div>
	<p class="muted">
		Phone: gallery → Audio → “App audio outputs” lists the apps playing sound; tap one to move it to another
		output. For a button, use the action “Move an app to an output”.
	</p>
</section>

<style>
	.card { margin-bottom: 16px; }
	.row { display: flex; align-items: center; gap: 8px; }
	.wrap { flex-wrap: wrap; }
	.grow { flex: 1; }
	.clip { border-top: 1px solid var(--line); padding: 10px 0; display: flex; flex-direction: column; gap: 6px; }
	.txt { font: inherit; padding: 7px 9px; border-radius: 8px; border: 1px solid var(--line); background: var(--bg); color: var(--text); }
	.name { min-width: 220px; }
	.hk { width: 140px; }
	.xs { width: 90px; }
	.small { font-size: 12px; }
	.ok { color: var(--ok); }
	.err { color: var(--danger, #ff453a); }
	.save { margin: -4px 0 16px; }
	label.inline { display: flex; flex-direction: row; align-items: center; gap: 6px; font-size: 13px; margin: 4px 0; }
	.file { cursor: pointer; padding: 6px 12px; border: 1px solid var(--line); border-radius: 8px; font-size: 13px; }
	.file input { display: none; }
</style>
