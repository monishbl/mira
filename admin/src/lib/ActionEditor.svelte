<script lang="ts">
	import ActionEditor from './ActionEditor.svelte';
	import { comboFromEvent } from './keys';
	import { api, type Action, type PluginManifest } from './api';
	import { onMount } from 'svelte';

	let plugins = $state<PluginManifest[]>([]);
	let clips = $state<{ id: string; name: string }[]>([]);
	onMount(() => {
		api.plugins().then((r) => (plugins = r.plugins.filter((p) => !p.status.error).map((p) => p.status.manifest))).catch(() => {});
		api.config().then((c) => (modes = c.modes ?? [])).catch(() => {});
		fetch('/api/sound').then((r) => r.json()).then((r) => (clips = r.config?.clips ?? [])).catch(() => {});
	});

	let {
		action = $bindable(),
		targets = [],
		onremove
	}: { action: Action; targets?: { id: string; label: string }[]; onremove?: () => void } = $props();

	let modes = $state<{ id: string; name: string }[]>([]);
	const TYPES: Record<string, string> = {
		hotkey: 'Key combo',
		launch: 'Open app / file / URL',
		type: 'Type text',
		media: 'Media control',
		volume: 'Volume',
		mute: 'Mute',
		multi: 'Several steps',
		delay: 'Wait',
		http: 'Call a web link (webhook)',
		obs: 'OBS',
		discord: 'Discord',
		meeting: 'Meeting (Zoom / Teams / Meet)',
		radio: 'Radio station',
		show_page: 'Show a screen on the phone',
		toast: 'Show a message on the phone',
		home_assistant: 'Home Assistant',
		mode: 'Switch a mode',
		mqtt: 'Send a smart-home message (MQTT)',
		desktop: 'Desktop (windows, brightness, focus…)',
		plugin: 'Add-on action',
		sound: 'Soundboard clip',
		sound_stop: 'Stop soundboard',
		panic_mute: 'Mute everything (emergency)',
		sleep_timer: 'Sleep timer',
		route_app: 'Send an app’s sound to other speakers',
		audio_device: 'Switch speakers / mic',
		dev: 'Task / container / service'
	};
	const DESKTOP_PRESETS: [string, Record<string, unknown>][] = [
		['Window: left half', { op: 'snap', to: 'left' }],
		['Window: right half', { op: 'snap', to: 'right' }],
		['Window: maximize', { op: 'snap', to: 'maximize' }],
		['Window: fullscreen', { op: 'snap', to: 'fullscreen' }],
		['Next desktop', { op: 'space', to: '+1' }],
		['Previous desktop', { op: 'space', to: '-1' }],
		['Desktop 1', { op: 'space', to: '1' }],
		['Power: performance', { op: 'power', profile: 'performance' }],
		['Power: balanced', { op: 'power', profile: 'balanced' }],
		['Power: power saver', { op: 'power', profile: 'power-saver' }],
		['Keep awake (toggle)', { op: 'keep_awake' }],
		['Screenshot', { op: 'screenshot', what: 'screen' }],
		['Brightness +10%', { op: 'brightness', target: 'all', step: 0.1 }],
		['Brightness −10%', { op: 'brightness', target: 'all', step: -0.1 }],
		['Next slide', { op: 'presenter', key: 'next' }],
		['Previous slide', { op: 'presenter', key: 'prev' }],
		['Black screen', { op: 'presenter', key: 'black' }]
	];
	const DEFAULTS: Record<string, Action> = {
		hotkey: { type: 'hotkey', keys: '' },
		launch: { type: 'launch', target: '', args: [] },
		type: { type: 'type', text: '' },
		media: { type: 'media', cmd: 'PlayPause' },
		volume: { type: 'volume', target: 'out:default', step: 0.05 },
		mute: { type: 'mute', target: 'in:default' },
		multi: { type: 'multi', actions: [] },
		delay: { type: 'delay', ms: 100 },
		http: { type: 'http', method: 'POST', url: '', headers: {}, body: '' },
		obs: { type: 'obs', request: 'ToggleRecord', data: null },
		discord: { type: 'discord', cmd: 'mute' },
		meeting: { type: 'meeting', cmd: 'mute' },
		radio: { type: 'radio', station: '' },
		show_page: { type: 'show_page', page: '' },
		toast: { type: 'toast', text: '' },
		home_assistant: { type: 'home_assistant', service: 'light.toggle', entity: '' },
		mode: { type: 'mode', mode: '', op: '' },
		mqtt: { type: 'mqtt', topic: '', payload: '', retain: false },
		desktop: { type: 'desktop', cmd: { op: 'snap', to: 'left' } },
		plugin: { type: 'plugin', plugin: '', action: '' },
		sound: { type: 'sound', clip: '' },
		sound_stop: { type: 'sound_stop' },
		panic_mute: { type: 'panic_mute' },
		sleep_timer: { type: 'sleep_timer', minutes: 30, suspend: false },
		route_app: { type: 'route_app', app: '', output: '' },
		audio_device: { type: 'audio_device', target: 'out:next' },
		dev: { type: 'dev', target: '', op: 'toggle' }
	};

	// Targets for the "Task / container / service" action (loaded on demand).
	let devTargets = $state<{ target: string; label: string; kind: string }[] | null>(null);
	$effect(() => {
		if (action.type === 'dev' && devTargets === null) {
			devTargets = [];
			fetch('/api/dev/targets').then((r) => r.json()).then((t) => (devTargets = t)).catch(() => {});
		}
	});

	let recording = $state(false);
	function record(e: KeyboardEvent) {
		if (!recording) return;
		e.preventDefault();
		const c = comboFromEvent(e);
		if (c) {
			action.keys = c;
			recording = false;
		}
	}

	const allTargets = $derived([
		{ id: 'out:default', label: 'Default output' },
		{ id: 'in:default', label: 'Default microphone' },
		...targets.filter((t) => !t.id.endsWith(':default'))
	]);

	const volMode = $derived(action.type === 'volume' ? (action.set != null ? 'set' : 'step') : '');
	const muteMode = $derived(action.mute === true ? 'mute' : action.mute === false ? 'unmute' : 'toggle');
	const seek = $derived(typeof action.cmd === 'object' && action.cmd !== null);
</script>

<svelte:window onkeydown={record} />

<div class="action">
	<div class="row">
		<select
			value={action.type}
			onchange={(e) => (action = structuredClone(DEFAULTS[(e.currentTarget as HTMLSelectElement).value]))}
		>
			{#each Object.entries(TYPES) as [k, v] (k)}<option value={k}>{v}</option>{/each}
		</select>
		{#if onremove}<button class="x" title="Remove step" onclick={onremove}>✕</button>{/if}
	</div>

	{#if action.type === 'hotkey'}
		<div class="row">
			<input type="text" placeholder="ctrl+shift+t" bind:value={action.keys} />
			<button class:primary={recording} onclick={() => (recording = !recording)}>
				{recording ? 'Press keys…' : '⏺ Record'}
			</button>
		</div>
	{:else if action.type === 'launch'}
		<input type="text" placeholder="firefox · /path/to/file · https://… · spotify:…" bind:value={action.target} />
		<input
			type="text"
			placeholder="extra options (optional)"
			value={((action.args as string[]) ?? []).join(' ')}
			onchange={(e) => (action.args = (e.currentTarget as HTMLInputElement).value.split(' ').filter(Boolean))}
		/>
	{:else if action.type === 'type'}
		<textarea rows="3" bind:value={action.text}></textarea>
	{:else if action.type === 'delay'}
		<div class="row"><input type="number" min="0" max="60000" bind:value={action.ms} /> <span class="muted">ms</span></div>
	{:else if action.type === 'media'}
		<div class="row">
			<select
				value={seek ? 'Seek' : (action.cmd as string)}
				onchange={(e) => {
					const v = (e.currentTarget as HTMLSelectElement).value;
					action.cmd = v === 'Seek' ? { Seek: 0 } : v;
				}}
			>
				{#each ['PlayPause', 'Play', 'Pause', 'Next', 'Previous', 'Seek'] as c (c)}<option>{c}</option>{/each}
			</select>
			{#if seek}
				<input type="number" min="0" bind:value={(action.cmd as { Seek: number }).Seek} />
				<span class="muted">ms</span>
			{/if}
		</div>
	{:else if action.type === 'volume' || action.type === 'mute'}
		<select bind:value={action.target}>
			{#each allTargets as t (t.id)}<option value={t.id}>{t.label}</option>{/each}
		</select>
		{#if action.type === 'volume'}
			<div class="row">
				<select
					value={volMode}
					onchange={(e) => {
						if ((e.currentTarget as HTMLSelectElement).value === 'set') {
							action.set = 0.5;
							delete action.step;
						} else {
							action.step = 0.05;
							delete action.set;
						}
					}}
				>
					<option value="step">Change by</option>
					<option value="set">Set to</option>
				</select>
				{#if volMode === 'set'}
					<input type="range" min="0" max="1" step="0.01" bind:value={action.set} />
					<span>{Math.round((action.set as number) * 100)}%</span>
				{:else}
					<input type="number" min="-1" max="1" step="0.01" bind:value={action.step} />
					<span class="muted">(0.05 = 5%)</span>
				{/if}
			</div>
		{:else}
			<select
				value={muteMode}
				onchange={(e) => {
					const v = (e.currentTarget as HTMLSelectElement).value;
					if (v === 'toggle') delete action.mute;
					else action.mute = v === 'mute';
				}}
			>
				<option value="toggle">Toggle</option>
				<option value="mute">Mute</option>
				<option value="unmute">Unmute</option>
			</select>
		{/if}
	{:else if action.type === 'http'}
		<div class="row">
			<select bind:value={action.method}>
				{#each ['GET', 'POST', 'PUT', 'PATCH', 'DELETE'] as m (m)}<option>{m}</option>{/each}
			</select>
			<input type="text" placeholder="https://…" bind:value={action.url} />
		</div>
		<input
			type="text"
			placeholder="headers: Content-Type: application/json; Authorization: Bearer …"
			value={Object.entries((action.headers as Record<string, string>) ?? {}).map(([k, v]) => `${k}: ${v}`).join('; ')}
			onchange={(e) =>
				(action.headers = Object.fromEntries(
					(e.currentTarget as HTMLInputElement).value
						.split(';')
						.map((h) => h.split(':').map((x) => x.trim()))
						.filter((p) => p[0])
						.map((p) => [p[0], p.slice(1).join(':')])
				))}
		/>
		<textarea rows="3" placeholder="body (optional)" bind:value={action.body}></textarea>
	{:else if action.type === 'show_page'}
		<input type="text" placeholder="screen name, e.g. Controls" bind:value={action.page} />
	{:else if action.type === 'toast'}
		<input type="text" placeholder="message" bind:value={action.text} />
	{:else if action.type === 'radio'}
		<input type="text" placeholder="station name (empty = stop)" bind:value={action.station} />
	{:else if action.type === 'obs'}
		<select bind:value={action.request}>
			{#each ['ToggleRecord', 'ToggleStream', 'ToggleRecordPause', 'SetCurrentProgramScene', 'ToggleInputMute', 'ToggleSourceVisibility', 'ToggleReplayBuffer', 'SaveReplayBuffer', 'SetCurrentSceneTransition', 'ToggleVirtualCam'] as r (r)}<option>{r}</option>{/each}
		</select>
		{#if action.request === 'ToggleSourceVisibility'}
			<input type="text" placeholder="source name (in the current scene)" value={(action.data as Record<string, string>)?.sourceName ?? ''}
				onchange={(e) => (action.data = { sourceName: (e.currentTarget as HTMLInputElement).value })} />
		{/if}
		{#if action.request === 'SetCurrentProgramScene'}
			<input type="text" placeholder="scene name" value={(action.data as Record<string, string>)?.sceneName ?? ''}
				onchange={(e) => (action.data = { sceneName: (e.currentTarget as HTMLInputElement).value })} />
		{:else if action.request === 'SetCurrentSceneTransition'}
			<input type="text" placeholder="transition name, e.g. Fade" value={(action.data as Record<string, string>)?.transitionName ?? ''}
				onchange={(e) => (action.data = { transitionName: (e.currentTarget as HTMLInputElement).value })} />
		{:else if action.request === 'ToggleInputMute'}
			<input type="text" placeholder="input name (e.g. Mic/Aux)" value={(action.data as Record<string, string>)?.inputName ?? ''}
				onchange={(e) => (action.data = { inputName: (e.currentTarget as HTMLInputElement).value })} />
		{/if}
	{:else if action.type === 'discord'}
		<select bind:value={action.cmd}>
			<option value="mute">Toggle mute</option>
			<option value="deafen">Toggle deafen</option>
			<option value="leave">Leave voice channel</option>
			<option value="ptt_down">Push to talk: press</option>
			<option value="ptt_up">Push to talk: release</option>
		</select>
	{:else if action.type === 'meeting'}
		<div class="row">
			<select bind:value={action.cmd}>
				<option value="mute">Mute / unmute</option>
				<option value="camera">Camera on / off</option>
				<option value="hand">Raise / lower hand</option>
				<option value="leave">Leave</option>
			</select>
			<select value={(action.app as string) ?? ''} onchange={(e) => { const v = (e.currentTarget as HTMLSelectElement).value; if (v) action.app = v; else delete action.app; }}>
				<option value="">The meeting that's on</option>
				<option value="zoom">Zoom</option>
				<option value="teams">Teams</option>
				<option value="meet">Google Meet</option>
			</select>
		</div>
	{:else if action.type === 'home_assistant'}
		<div class="row">
			<input type="text" placeholder="service, e.g. light.toggle" bind:value={action.service} />
			<input type="text" placeholder="entity, e.g. light.desk" bind:value={action.entity} />
		</div>
	{:else if action.type === 'mode'}
		{#if modes.length === 0}
			<p class="muted">No modes yet. Make one under <a href="/rules">Automations</a>.</p>
		{:else}
			<div class="row">
				<select bind:value={action.mode}>
					<option value="" disabled>Choose…</option>
					{#each modes as m (m.id)}<option value={m.id}>{m.name}</option>{/each}
				</select>
				<select value={(action.op as string) ?? ''} onchange={(e) => (action.op = (e.currentTarget as HTMLSelectElement).value)}>
					<option value="">on / off</option><option value="on">on</option><option value="off">off</option>
				</select>
			</div>
		{/if}
	{:else if action.type === 'mqtt'}
		<div class="row">
			<input type="text" placeholder="topic, e.g. home/desk/light/set" bind:value={action.topic} />
			<input type="text" placeholder="payload, e.g. ON" bind:value={action.payload} />
			<label class="inline"><input type="checkbox" bind:checked={action.retain as boolean} /> keep as the latest value</label>
		</div>
	{:else if action.type === 'dev'}
		<div class="row">
			<select bind:value={action.op}>
				{#each ['toggle', 'start', 'stop', 'restart'] as o (o)}<option>{o}</option>{/each}
			</select>
			<select bind:value={action.target}>
				<option value="" disabled>Choose…</option>
				{#each devTargets ?? [] as t (t.target)}<option value={t.target}>{t.kind}: {t.label}</option>{/each}
				{#if action.target && !(devTargets ?? []).some((t) => t.target === action.target)}<option value={action.target}>{action.target}</option>{/if}
			</select>
		</div>
		{#if devTargets && devTargets.length === 0}<p class="muted">Set up scripts, containers or services under <a href="/dev">Developer tools</a> first.</p>{/if}
	{:else if action.type === 'plugin'}
		{#if plugins.length === 0}
			<p class="muted">No add-ons installed. See Apps &amp; services → Add-ons.</p>
		{:else}
			{@const chosen = plugins.find((p) => p.id === action.plugin)}
			<div class="row">
				<select bind:value={action.plugin}>
					<option value="" disabled>Choose add-on…</option>
					{#each plugins as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
				</select>
				{#if chosen}
					<select bind:value={action.action}>
						<option value="" disabled>Choose action…</option>
						{#each chosen.actions as a (a.id)}<option value={a.id}>{a.name}</option>{/each}
					</select>
				{/if}
			</div>
		{/if}
	{:else if action.type === 'desktop'}
		<select
			value=""
			onchange={(e) => {
				const v = (e.currentTarget as HTMLSelectElement).value;
				if (v) action.cmd = JSON.parse(v);
			}}
		>
			<option value="">Pick a preset…</option>
			{#each DESKTOP_PRESETS as [label, cmd] (label)}<option value={JSON.stringify(cmd)}>{label}</option>{/each}
		</select>
		<input
			type="text"
			value={JSON.stringify(action.cmd)}
			onchange={(e) => {
				try {
					action.cmd = JSON.parse((e.currentTarget as HTMLInputElement).value);
				} catch {
					/* keep the last valid one */
				}
			}}
		/>
		<span class="muted">Snippets, focus profiles, layouts and display setups are set up on the Desktop page.</span>
	{:else if action.type === 'sound'}
		{#if clips.length === 0}
			<p class="muted">No clips yet. Add them under Audio.</p>
		{:else}
			<select bind:value={action.clip}>
				<option value="" disabled>Choose clip…</option>
				{#each clips as c (c.id)}<option value={c.id}>{c.name}</option>{/each}
			</select>
		{/if}
	{:else if action.type === 'panic_mute'}
		<p class="muted">Mutes every mic and output and deafens Discord; press again to put it all back.</p>
	{:else if action.type === 'sleep_timer'}
		<div class="row">
			<input type="number" min="0" max="1440" bind:value={action.minutes} /> <span class="muted">minutes (pressing again cancels)</span>
			<label class="inline"><input type="checkbox" bind:checked={action.suspend as boolean} /> then suspend the PC</label>
		</div>
	{:else if action.type === 'route_app'}
		<div class="row">
			<input type="text" placeholder="app, as the mixer names it (e.g. Spotify)" bind:value={action.app} />
			<select bind:value={action.output}>
				{#each allTargets.filter((t) => t.id.startsWith('out:') && t.id !== 'out:default' && !t.id.startsWith('out:mira_')) as t (t.id)}<option value={t.id}>{t.label}</option>{/each}
			</select>
		</div>
	{:else if action.type === 'audio_device'}
		<div class="row">
			<select bind:value={action.target}>
				<option value="out:next">Next output (cycle)</option>
				<option value="in:next">Next microphone (cycle)</option>
				{#each allTargets.filter((t) => /^(out|in):/.test(t.id) && !t.id.endsWith(':default') && !/^(out|in):mira_(?!phone_mic$)/.test(t.id)) as t (t.id)}<option value={t.id}>{t.id.startsWith('out:') ? 'Output' : 'Input'}: {t.label}</option>{/each}
				{#if action.target && !String(action.target).endsWith(':next') && !allTargets.some((t) => t.id === action.target)}<option value={action.target}>{action.target}</option>{/if}
			</select>
			<input type="text" placeholder="or part of a name, e.g. headset" bind:value={action.target} />
		</div>
		<span class="muted">Also moves what's already playing (or recording). Part of a name works too, e.g. “headset”.</span>
	{:else if action.type === 'multi'}
		<div class="steps">
			{#each action.actions as Action[] as _, i (i)}
				<ActionEditor
					bind:action={(action.actions as Action[])[i]}
					{targets}
					onremove={() => (action.actions as Action[]).splice(i, 1)}
				/>
			{/each}
			<button onclick={() => (action.actions as Action[]).push(structuredClone(DEFAULTS.hotkey))}>+ Add step</button>
		</div>
	{/if}
</div>

<style>
	.action { display: flex; flex-direction: column; gap: 8px; padding: 10px; border: 1px solid var(--line); border-radius: 10px; }
	.row { display: flex; gap: 8px; align-items: center; }
	select, input[type='number'] { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	.steps { display: flex; flex-direction: column; gap: 8px; padding-left: 12px; border-left: 2px solid var(--accent-soft); }
	.x { padding: 4px 8px; margin-left: auto; }
</style>
