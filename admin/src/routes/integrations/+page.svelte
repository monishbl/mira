<script lang="ts">
	import { api, type Status } from '#lib/api.js';
	import { onMount } from 'svelte';

	let status = $state<Status | null>(null);
	onMount(async () => (status = await api.status().catch(() => null)));

	const os = $derived(status?.os ?? '');
	const builtin = $derived([
		{ name: 'Audio & mixer', on: status?.features.audio, how: os === 'windows' ? 'WASAPI' : 'PipeWire / PulseAudio' },
		{ name: 'Now playing', on: status?.features.media, how: os === 'windows' ? 'Windows media session' : 'MPRIS (any player)' },
		{ name: 'Hotkeys & typing', on: true, how: os === 'windows' ? 'SendInput' : 'uinput virtual keyboard' },
		{ name: 'Launch apps & URLs', on: true, how: 'system handler' },
		{ name: 'System stats', on: true, how: 'CPU, memory, disks, network, temps' }
	]);
	const planned = [
		['Weather', 'Open-Meteo, no API key', 'M7'],
		['AI sessions gallery', 'Claude Code, Codex, OpenCode: activity, waits, usage', 'M7'],
		['OBS', 'scenes, record, stream (obs-websocket)', 'M7'],
		['Home Assistant', 'entities, scenes, automations', 'M7'],
		['Discord', 'mute / deafen', 'M7'],
		['Webhooks', 'in and out', 'M7'],
		['Spotify', 'playlists, queue (works on free)', 'later'],
		['Cider', 'Apple Music queue via local RPC', 'later'],
		['YouTube Music', 'th-ch desktop app API', 'later'],
		['WASM plugins', 'third-party integrations', 'M4']
	];
</script>

<h1>Integrations</h1>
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
	.item { display: flex; justify-content: space-between; align-items: center; gap: 12px; padding: 10px 0;
		border-bottom: 1px solid var(--line); }
	.item:last-child { border-bottom: 0; }
</style>
