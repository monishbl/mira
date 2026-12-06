<script lang="ts">
	import { onMount } from 'svelte';
	import { api } from '#lib/api.js';
	import { comboFromEvent } from '#lib/keys.js';

	type Clip = {
		id: string;
		name: string;
		file: string;
		volume: number;
		hotkey?: string;
		color?: string;
		icon?: string;
		start?: number;
		end?: number;
	};
	type Ducking = { level: number; meeting: boolean; discord_speaking: boolean; discord_call: boolean; apps?: string[]; off?: boolean };
	type SoundCfg = { clips?: Clip[]; to_mic?: boolean; ducking?: Ducking | null; gnome_hotkeys?: boolean };
	type SoundState = {
		playing: string[];
		looping: string[];
		panic: boolean;
		panic_muted: string[];
		sleep_until: number | null;
		ducked: boolean;
		mic_ready: boolean;
		lengths: Record<string, number>;
	};
	type SoundInfo = {
		config: SoundCfg;
		state: SoundState;
		dir: string;
		missing: string[];
		missing_tools: string[];
		mic_label: string;
		hyprland: boolean;
		/** Who binds hotkeys on this desktop. */
		hotkey_host?: 'hyprland' | 'sway' | 'kde' | 'gnome' | 'windows' | null;
		/** Mira registers clip hotkeys itself (Windows). */
		own_hotkeys?: boolean;
		/** Windows: virtual cables found, the mic apps should pick, setup help. */
		windows?: {
			cables: { product: string; render: string; render_id: string; capture: string | null }[];
			mic: string | null;
			help: string;
		} | null;
		hotkeys: string[];
		hotkey_conflicts: Record<string, string>;
		colors: string[];
	};

	// The phone's pad colours (iOS dark palette).
	const SWATCH: Record<string, string> = {
		red: '#ff453a', orange: '#ff9f0a', yellow: '#ffd60a', green: '#30d158', teal: '#64d2ff',
		blue: '#0a84ff', indigo: '#5e5ce6', purple: '#bf5af2', pink: '#ff375f', gray: '#8e8e93'
	};
	const EMOJI = ['📯', '👏', '😂', '🥁', '🔔', '💥', '🎺', '🎉', '😱', '🦗', '🐐', '🚨'];

	let info = $state<SoundInfo | null>(null);
	let clips = $state<Clip[]>([]);
	let toMic = $state(true);
	let gnomeHotkeys = $state(false);
	const HOST_NAME: Record<string, string> = { hyprland: 'Hyprland config', sway: 'Sway config', kde: 'KDE shortcuts', gnome: 'GNOME shortcuts', windows: 'other apps' };
	// Hotkeys can be bound here (GNOME: once switched on below).
	const canBind = $derived(!!info?.hotkey_host || !!info?.hyprland || !!info?.own_hotkeys);
	let duck = $state<Ducking>({ level: 0.3, meeting: true, discord_speaking: true, discord_call: false, apps: [] });
	let duckSet = $state(false); // ducking is set up (on or switched off)
	let duckOn = $state(false);
	let duckApps = $state('');
	let msg = $state('');
	let err = $state('');
	let dirty = $state(false);
	let sleepMin = $state(30);
	let sleepSuspend = $state(false);
	let previewing = $state<number | null>(null);
	let uploading = $state<{ done: number; total: number } | null>(null);
	let dropping = $state(false);
	let open = $state<number | null>(null); // the clip whose details are shown

	async function load() {
		const r = await fetch('/api/sound').then((r) => r.json()).catch(() => null);
		if (!r) return;
		info = r;
		if (!dirty) {
			clips = (r.config.clips ?? []).map((c: Clip) => ({ ...c, hotkey: c.hotkey ?? '', color: c.color ?? '', icon: c.icon ?? '', start: c.start ?? 0, end: c.end ?? 0 }));
			toMic = r.config.to_mic ?? true;
			gnomeHotkeys = r.config.gnome_hotkeys ?? false;
			duckSet = !!r.config.ducking;
			duckOn = !!r.config.ducking && !r.config.ducking.off;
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

	const touch = () => (dirty = true);

	function slug(s: string) {
		const base = s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 40) || 'clip';
		let id = base;
		for (let n = 2; clips.some((c) => c.id === id); n++) id = `${base}-${n}`;
		return id;
	}

	/** Uploads files (the picker or a drop), one at a time, each a new clip. */
	async function uploadFiles(files: File[]) {
		const audio = files.filter((f) => /\.(wav|flac|ogg|oga|opus|mp3|m4a|aac|webm|aiff?)$/i.test(f.name));
		const skipped = files.length - audio.length;
		err = '';
		if (!audio.length) {
			if (skipped) err = 'Those aren’t audio files (WAV, MP3, Ogg, FLAC, Opus, M4A…).';
			return;
		}
		uploading = { done: 0, total: audio.length };
		const failed: string[] = [];
		for (const f of audio) {
			const r = await fetch(`/api/sound/upload?name=${encodeURIComponent(f.name)}`, {
				method: 'POST',
				headers: { 'content-type': 'application/octet-stream' },
				body: f
			}).catch(() => null);
			const j = r ? await r.json().catch(() => ({})) : {};
			if (!r?.ok) failed.push(`${f.name}: ${j.error ?? r?.status ?? 'no answer'}`);
			else {
				const name = f.name.replace(/\.[^.]+$/, '').replace(/[_-]+/g, ' ').trim();
				clips = [...clips, { id: slug(name), name, file: j.file, volume: 1, hotkey: '', color: '', icon: '', start: 0, end: 0 }];
				dirty = true;
			}
			uploading = { done: uploading!.done + 1, total: audio.length };
		}
		uploading = null;
		if (failed.length) err = `Not added: ${failed.join('; ')}`;
		else msg = `${audio.length} clip${audio.length > 1 ? 's' : ''} added${skipped ? ` (${skipped} non-audio file${skipped > 1 ? 's' : ''} skipped)` : ''} — Save to keep them.`;
	}

	function upload(e: Event) {
		const input = e.currentTarget as HTMLInputElement;
		uploadFiles(Array.from(input.files ?? []));
		input.value = '';
	}

	function drop(e: DragEvent) {
		dropping = false;
		if (!e.dataTransfer?.files.length) return;
		e.preventDefault();
		uploadFiles(Array.from(e.dataTransfer.files));
	}

	function addPath() {
		clips = [...clips, { id: slug('clip'), name: 'New clip', file: '', volume: 1, hotkey: '', color: '', icon: '', start: 0, end: 0 }];
		open = clips.length - 1;
		dirty = true;
	}

	// ---- reorder (drag a row by its handle; the order is the phone's) ----
	let dragFrom = $state<number | null>(null);
	let dragOver = $state<number | null>(null);
	function move(from: number, to: number) {
		if (from === to) return;
		const c = [...clips];
		const [x] = c.splice(from, 1);
		c.splice(to, 0, x);
		clips = c;
		if (open === from) open = to;
		dirty = true;
	}

	/** Two clips on the same combo (any order of modifiers). */
	function comboKey(h: string) {
		const p = h.toLowerCase().split('+').map((s) => s.trim()).filter(Boolean);
		const key = p.pop() ?? '';
		return [...new Set(p.map((m) => (m === 'control' ? 'ctrl' : ['meta', 'win', 'cmd', 'logo'].includes(m) ? 'super' : m)))].sort().join('+') + '+' + key;
	}
	const dupHotkey = $derived.by(() => {
		const seen = new Map<string, string>();
		const out: Record<number, string> = {};
		clips.forEach((c, i) => {
			if (!c.hotkey?.trim()) return;
			const k = comboKey(c.hotkey);
			if (seen.has(k)) out[i] = `same hotkey as “${seen.get(k)}”`;
			else seen.set(k, c.name);
		});
		return out;
	});

	async function save() {
		err = msg = '';
		if (Object.keys(dupHotkey).length) {
			err = 'Two clips share a hotkey — change one first.';
			return;
		}
		const bad = clips.find((c) => (c.end ?? 0) > 0 && (c.end ?? 0) <= (c.start ?? 0));
		if (bad) {
			err = `“${bad.name}”: the trim end must come after the start.`;
			return;
		}
		const cfg: SoundCfg = {
			clips: clips.map((c) => ({
				...c,
				name: c.name.trim(),
				file: c.file.trim(),
				hotkey: (c.hotkey ?? '').trim(),
				icon: (c.icon ?? '').trim(),
				start: Math.max(0, Number(c.start) || 0),
				end: Math.max(0, Number(c.end) || 0)
			})),
			to_mic: toMic,
			gnome_hotkeys: gnomeHotkeys,
			// Switched off keeps its settings (the phone's ducking tile turns it back on).
			ducking: duckOn || duckSet ? { ...duck, off: !duckOn, apps: duckApps.split(',').map((s) => s.trim()).filter(Boolean) } : null
		};
		const r = await fetch('/api/sound', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(cfg) });
		const j = await r.json().catch(() => ({}));
		if (!r.ok) {
			err = j.error ?? `${r.status}`;
			return;
		}
		dirty = false;
		msg = 'Saved. On the phone: gallery → Audio → Soundboard.';
		await load();
	}

	const run = (a: Record<string, unknown>) =>
		api.run(a as never).then(load).catch((e) => (err = e.message));

	/** Plays a clip as it is now (saved or not) on this PC's speakers only. */
	async function preview(i: number) {
		err = '';
		const c = clips[i];
		const r = await fetch('/api/sound/preview', {
			method: 'POST',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify({ ...c, id: c.id || 'preview', start: Number(c.start) || 0, end: Number(c.end) || 0 })
		});
		const j = await r.json().catch(() => ({}));
		if (!r.ok) {
			err = `${c.name}: ${j.error ?? r.status}`;
			previewing = null;
			return;
		}
		previewing = j.playing ? i : null;
		// Lit while it plays (the length, when known).
		const ms = info?.state.lengths?.[c.id];
		if (j.playing) setTimeout(() => previewing === i && (previewing = null), Math.min(ms ?? 4000, 60000) + 300);
	}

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
		if (e.key === 'Escape') {
			recording = null;
			return;
		}
		const c = comboFromEvent(e);
		if (c) {
			clips[recording].hotkey = c;
			recording = null;
			dirty = true;
		}
	}

	const secs = (ms?: number) => (ms == null ? '' : ms < 60000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.floor(ms / 60000)}:${String(Math.round((ms % 60000) / 1000)).padStart(2, '0')}`);

	const sleepLeft = $derived(
		info?.state.sleep_until ? Math.max(0, Math.round((info.state.sleep_until - Date.now() / 1000) / 60)) : null
	);
</script>

<svelte:window onkeydown={record} />

<h1>Audio</h1>

{#if info?.missing_tools?.length}
	<p class="err">Missing on this PC: {info.missing_tools.join(', ')} (PipeWire's pw-cat plays the clips; ffmpeg reads the files).</p>
{/if}
{#if err}<p class="err">{err}</p>{/if}
{#if msg}<p class="ok">{msg}</p>{/if}

<section
	class="card"
	class:dropping
	ondragover={(e) => {
		if (e.dataTransfer?.types.includes('Files')) {
			e.preventDefault();
			dropping = true;
		}
	}}
	ondragleave={(e) => {
		if (e.currentTarget === e.target) dropping = false;
	}}
	ondrop={drop}
	aria-label="Soundboard"
>
	<div class="row">
		<h2>Soundboard</h2>
		<span class="grow"></span>
		{#if info?.state.playing.length}<button onclick={() => run({ type: 'sound_stop' })}>■ Stop all</button>{/if}
	</div>
	{#if info?.windows}
		<p class="muted">
			Clips play on your speakers and, so a call hears them, into a virtual audio cable together with your real
			mic. In Discord (Settings → Voice &amp; Video → Input device), Zoom or OBS, pick
			<b>{info.windows.mic ?? 'the cable’s output'}</b> as the microphone.
			{#if info.windows.cables.length}Using {info.windows.cables[0].product} ({info.windows.cables[0].render}).{/if}
		</p>
		{#if info.windows.help}<p class="err">{info.windows.help}.</p>{/if}
	{:else}
		<p class="muted">
			Clips play on your speakers and, so a call hears them, into the microphone
			<b>{info?.mic_label ?? 'Mira Mic (soundboard)'}</b>: your real mic mixed with the clips. In Discord
			(Settings → Voice &amp; Video → Input device), Zoom or OBS, pick that microphone. It's created the first
			time a clip plays (or with the button) and removed when Mira stops.
		</p>
	{/if}
	<div class="row">
		<span class="badge" class:off={!info?.state.mic_ready}>{info?.state.mic_ready ? 'mic ready' : 'mic not created yet'}</span>
		{#if !info?.state.mic_ready}<button onclick={makeMic}>Create the mic now</button>{/if}
		<label class="inline"><input type="checkbox" bind:checked={toMic} onchange={touch} /> also play clips into the mic</label>
	</div>

	{#if !clips.length}
		<div class="empty">
			<p><b>No clips yet.</b> Drop sound files here, or use “Upload sounds”. Each becomes a pad on the phone's Soundboard widget, in this order.</p>
		</div>
	{/if}

	<ol class="clips">
		{#each clips as c, i (c.id + i)}
			<li
				class="clip"
				class:over={dragOver === i && dragFrom !== i}
				class:lifted={dragFrom === i}
				ondragover={(e) => {
					if (dragFrom === null) return;
					e.preventDefault();
					dragOver = i;
				}}
				ondrop={(e) => {
					if (dragFrom === null) return;
					e.preventDefault();
					e.stopPropagation();
					move(dragFrom, i);
					dragFrom = dragOver = null;
				}}
			>
				<div class="row">
					<span
						class="handle"
						draggable="true"
						role="button"
						tabindex="0"
						aria-label="Drag to reorder"
						title="Drag to reorder"
						ondragstart={(e) => {
							dragFrom = i;
							e.dataTransfer?.setData('text/plain', String(i));
							if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
						}}
						ondragend={() => (dragFrom = dragOver = null)}
						onkeydown={(e) => {
							if (e.key === 'ArrowUp' && i > 0) move(i, i - 1);
							if (e.key === 'ArrowDown' && i < clips.length - 1) move(i, i + 1);
						}}>⠿</span
					>
					<span class="pad" style:background={c.color ? SWATCH[c.color] + '55' : undefined} style:border-color={c.color ? SWATCH[c.color] : undefined}>
						{c.icon || '♪'}
					</span>
					<input class="txt name" bind:value={c.name} oninput={touch} aria-label="Name" />
					<span class="muted small">{secs(info?.state.lengths?.[c.id])}</span>
					{#if c.hotkey}<span class="kbd">{c.hotkey}</span>{/if}
					{#if info?.state.playing.includes(c.id)}<span class="badge">{info.state.looping?.includes(c.id) ? 'looping' : 'playing'}</span>{/if}
					<span class="grow"></span>
					<button disabled={!c.file} title="Play on this PC's speakers only (not into the mic)" class:primary={previewing === i} onclick={() => preview(i)}>
						{previewing === i ? '■ Stop' : '▶ Preview'}
					</button>
					<button onclick={() => (open = open === i ? null : i)} aria-expanded={open === i}>{open === i ? 'Done' : 'Edit'}</button>
				</div>
				{#if info?.missing.includes(c.id)}<p class="err small">The sound file is gone: {c.file}</p>{/if}
				{#if dupHotkey[i]}<p class="err small">Hotkey {c.hotkey}: {dupHotkey[i]}. Only one can be bound.</p>{/if}
				{#if c.hotkey && !dirty && canBind && info?.hotkey_conflicts?.[c.id]}
					<p class="err small">
						Hotkey {c.hotkey} isn't bound: {info.hotkey_conflicts[c.id]}. Pick another combo{info.own_hotkeys
							? ''
							: `, or free it in your ${HOST_NAME[info.hotkey_host ?? 'hyprland']}`}.
					</p>
				{/if}
				{#if open === i}
					<div class="details">
						<div class="row wrap">
							<span class="lbl">File</span>
							<input class="txt grow" bind:value={c.file} oninput={touch} aria-label="File" />
						</div>
						<div class="row wrap">
							<span class="lbl">Colour</span>
							<button class="sw none" class:sel={!c.color} title="None" onclick={() => { c.color = ''; touch(); }}>∅</button>
							{#each info?.colors ?? Object.keys(SWATCH) as name}
								<button class="sw" class:sel={c.color === name} style:background={SWATCH[name]} title={name} aria-label={name} onclick={() => { c.color = name; touch(); }}></button>
							{/each}
						</div>
						<div class="row wrap">
							<span class="lbl">Icon</span>
							<input class="txt emoji" bind:value={c.icon} oninput={touch} maxlength="8" aria-label="Emoji" />
							{#each EMOJI as e}
								<button class="em" class:sel={c.icon === e} onclick={() => { c.icon = c.icon === e ? '' : e; touch(); }}>{e}</button>
							{/each}
						</div>
						<div class="row wrap">
							<span class="lbl">Volume</span>
							<input class="vol" type="range" min="0" max="1.5" step="0.05" bind:value={c.volume} oninput={touch} />
							<span class="small">{Math.round(c.volume * 100)}%</span>
						</div>
						<div class="row wrap">
							<span class="lbl">Trim</span>
							<span class="muted small">from</span>
							<input class="txt xs" type="number" min="0" step="0.1" bind:value={c.start} oninput={touch} aria-label="Start (seconds)" />
							<span class="muted small">to</span>
							<input class="txt xs" type="number" min="0" step="0.1" bind:value={c.end} oninput={touch} aria-label="End (seconds, 0 = the end)" />
							<span class="muted small">seconds (0 = the end) · Preview plays the trimmed clip</span>
						</div>
						<div class="row wrap">
							<span class="lbl">PC hotkey</span>
							{#if canBind}
								<input class="txt hk" bind:value={c.hotkey} oninput={touch} aria-label="Hotkey" />
								<button class:primary={recording === i} onclick={() => (recording = recording === i ? null : i)}>
									{recording === i ? 'Press the keys… (Esc cancels)' : '⏺ Record'}
								</button>
								{#if c.hotkey}<button onclick={() => { c.hotkey = ''; touch(); }}>Clear</button>{/if}
								{#if info?.hotkey_host === 'gnome' && !gnomeHotkeys}
									<span class="muted small">Switch on “Add hotkeys to GNOME's shortcuts” below to bind it.</span>
								{/if}
							{:else}
								<span class="muted small">This desktop has no way for Mira to bind hotkeys: bind <code>mirad sound {c.id}</code> in its keyboard settings.</span>
							{/if}
						</div>
						<div class="row">
							<span class="grow"></span>
							<button class="danger" onclick={() => { clips = clips.filter((_, j) => j !== i); open = null; touch(); }}>Remove clip</button>
						</div>
					</div>
				{/if}
			</li>
		{/each}
	</ol>

	{#if info?.hotkey_host === 'gnome'}
		<label class="row small">
			<input type="checkbox" bind:checked={gnomeHotkeys} onchange={touch} />
			Add hotkeys to GNOME's shortcuts (they show in Settings → Keyboard → Custom Shortcuts as “Mira: …” and stay there until you switch this off)
		</label>
	{:else if info?.hotkey_host === 'kde'}
		<p class="muted small">Hotkeys are KDE global shortcuts while Mira runs (System Settings → Shortcuts → Mira).</p>
	{:else if info?.hotkey_host === 'sway'}
		<p class="muted small">Hotkeys are added to Sway while Mira runs (your config file isn't changed).</p>
	{:else if info?.hotkey_host === 'windows'}
		<p class="muted small">Hotkeys are registered with Windows while Mira runs (a combo another app already has can't be used).</p>
	{/if}

	<div class="row wrap">
		<label class="file">＋ Upload sounds<input type="file" accept="audio/*,.mp3,.wav,.ogg,.flac,.opus,.m4a" multiple onchange={upload} /></label>
		<button onclick={addPath}>＋ A file on this PC</button>
		{#if uploading}<span class="small">Uploading {uploading.done + 1} of {uploading.total}…</span>{/if}
		<span class="grow"></span>
		<span class="muted small">Drop files anywhere on this card · uploads go to {info?.dir ?? '…'}</span>
	</div>
</section>

<section class="card">
	<div class="row">
		<h2>Ducking</h2>
		<span class="grow"></span>
		<span class="badge" class:off={!info?.state.ducked}>{info?.state.ducked ? 'ducking now' : duckOn ? 'on' : 'off'}</span>
	</div>
	<p class="muted">During calls, other apps (music, videos) drop to a share of their volume and come back after. The phone's “Ducking on/off” tile switches it.</p>
	<label class="inline"><input type="checkbox" bind:checked={duckOn} onchange={touch} /> Lower other apps during calls</label>
	{#if duckOn}
		<div class="row wrap">
			<span class="muted small">Lower to</span>
			<input class="vol" type="range" min="0" max="1" step="0.05" bind:value={duck.level} oninput={touch} />
			<span class="small">{Math.round(duck.level * 100)}%</span>
		</div>
		<label class="inline"><input type="checkbox" bind:checked={duck.meeting} onchange={touch} /> while a Zoom / Teams / Meet call is on</label>
		<label class="inline"><input type="checkbox" bind:checked={duck.discord_speaking} onchange={touch} /> while someone speaks in Discord voice (needs Discord connected under Integrations)</label>
		<label class="inline"><input type="checkbox" bind:checked={duck.discord_call} onchange={touch} /> the whole time I'm in a Discord voice channel</label>
		<div class="row wrap">
			<span class="muted small">Only these apps</span>
			<input class="txt grow" bind:value={duckApps} oninput={touch} aria-label="Only these apps (comma separated; empty = every app except the call)" />
		</div>
		<p class="muted small">Only these apps: comma separated, e.g. Spotify, Firefox. Empty = every app except the call.</p>
	{/if}
</section>

<div class="row save">
	<button class="primary" disabled={!dirty} onclick={save}>Save</button>
	{#if dirty}<span class="muted small">Unsaved changes</span>{/if}
</div>

<section class="card">
	<div class="row"><h2>Emergency mute</h2><span class="grow"></span>
		<span class="badge" class:off={!info?.state.panic} class:alarm={info?.state.panic}>{info?.state.panic ? 'everything muted' : 'off'}</span>
		<button class:danger={!info?.state.panic} onclick={() => run({ type: 'panic_mute' })}>{info?.state.panic ? 'Restore' : 'Mute everything'}</button>
	</div>
	{#if info?.state.panic && info.state.panic_muted?.length}
		<p class="small">Muted: {info.state.panic_muted.join(', ')}</p>
	{/if}
	<p class="muted">
		Mutes every microphone and output, stops the soundboard and deafens Discord (when connected). Again puts back
		exactly what it changed. Phone: gallery → Audio → “Mute everything”.
	</p>
</section>

<section class="card">
	<div class="row"><h2>Sleep timer</h2><span class="grow"></span>
		<span class="badge" class:off={sleepLeft === null}>{sleepLeft === null ? 'off' : `${sleepLeft} min left`}</span>
	</div>
	<p class="muted">Fades the music out, pauses it, puts the volumes back, and can suspend the PC. Phone: gallery → Audio → Sleep timer.</p>
	<div class="row">
		{#if sleepLeft === null}
			<input class="txt xs" type="number" min="1" max="1440" bind:value={sleepMin} aria-label="Minutes" /> <span class="muted small">minutes</span>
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
		Phone: gallery → Audio → “App audio outputs” lists the apps playing sound; tap one for its volume, mute and
		output. For a button, use the action “Move an app to an output”.
	</p>
</section>

<style>
	.card { margin-bottom: 16px; }
	.card.dropping { outline: 2px dashed var(--accent); outline-offset: -6px; }
	.row { display: flex; align-items: center; gap: 8px; }
	.wrap { flex-wrap: wrap; }
	.grow { flex: 1; }
	.clips { list-style: none; margin: 8px 0; padding: 0; }
	.clip { border-top: 1px solid var(--line); padding: 8px 0; display: flex; flex-direction: column; gap: 6px; }
	.clip.over { box-shadow: inset 0 2px 0 var(--accent); }
	.clip.lifted { opacity: 0.45; }
	.handle { cursor: grab; color: var(--muted); padding: 4px 2px; user-select: none; font-size: 16px; }
	.pad { width: 32px; height: 32px; border-radius: 9px; display: inline-flex; align-items: center; justify-content: center; border: 1.5px solid var(--line); font-size: 17px; flex: none; }
	.kbd { font-family: 'JetBrains Mono', ui-monospace, monospace; font-size: 11px; border: 1px solid var(--line); border-radius: 5px; padding: 1px 5px; color: var(--muted); }
	.details { display: flex; flex-direction: column; gap: 8px; padding: 6px 0 4px 44px; }
	.lbl { width: 78px; flex: none; font-size: 12px; color: var(--muted); }
	.txt { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	.name { min-width: 160px; flex: 0 1 260px; }
	.hk { width: 140px; }
	.xs { width: 80px; }
	.emoji { width: 56px; text-align: center; font-size: 16px; }
	.vol { width: 200px; }
	.sw { width: 24px; height: 24px; border-radius: 50%; padding: 0; border: 2px solid transparent; }
	.sw.none { background: var(--bg); color: var(--muted); font-size: 12px; border-color: var(--line); }
	.sw.sel { outline: 2px solid var(--text); outline-offset: 1px; }
	.em { padding: 2px 5px; font-size: 16px; border-color: transparent; background: transparent; }
	.em.sel { border-color: var(--accent); }
	.empty { border: 1px dashed var(--line); border-radius: 10px; padding: 14px; margin: 10px 0; text-align: center; }
	.small { font-size: 12px; margin: 0; }
	.ok { color: var(--ok); }
	.err { color: var(--bad, #ff453a); }
	.danger { color: var(--bad, #ff453a); }
	.badge.alarm { background: var(--bad, #ff453a); color: white; }
	.save { margin: -4px 0 16px; }
	label.inline { display: flex; flex-direction: row; align-items: center; gap: 6px; font-size: 13px; margin: 4px 0; }
	.file { cursor: pointer; padding: 10px 16px; border-radius: 99px; background: var(--control); color: var(--ink); font-size: 13.5px; font-weight: 600; box-shadow: inset 0 1px 0 var(--sheen); }
	.file input { display: none; }
</style>
