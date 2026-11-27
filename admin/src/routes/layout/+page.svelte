<script lang="ts">
	import { api, kindName, type Config, type TileCfg } from '#lib/api.js';
	import { onMount } from 'svelte';

	let cfg = $state<Config | null>(null);
	let pageIdx = $state(0);
	let selected = $state<string | null>(null);
	let tileJson = $state('');
	let rawJson = $state('');
	let showRaw = $state(false);
	let msg = $state('');
	let err = $state('');

	onMount(load);

	async function load() {
		try {
			cfg = await api.config();
			rawJson = JSON.stringify(cfg, null, 2);
		} catch (e) {
			err = (e as Error).message;
		}
	}

	const tile = $derived(cfg?.pages[pageIdx]?.tiles.find((t) => t.id === selected) ?? null);

	function select(t: TileCfg) {
		selected = t.id;
		tileJson = JSON.stringify(t, null, 2);
		err = msg = '';
	}

	async function save(next: Config) {
		err = msg = '';
		try {
			await api.saveConfig(next);
			cfg = next;
			rawJson = JSON.stringify(next, null, 2);
			msg = 'Saved. Connected phones update right away.';
		} catch (e) {
			err = (e as Error).message;
		}
	}

	function applyTile() {
		if (!cfg || !tile) return;
		try {
			const edited = JSON.parse(tileJson) as TileCfg;
			const next: Config = structuredClone($state.snapshot(cfg));
			const tiles = next.pages[pageIdx].tiles;
			tiles[tiles.findIndex((t) => t.id === tile.id)] = edited;
			selected = edited.id;
			save(next);
		} catch (e) {
			err = `Invalid JSON: ${(e as Error).message}`;
		}
	}

	function applyRaw() {
		try {
			save(JSON.parse(rawJson));
		} catch (e) {
			err = `Invalid JSON: ${(e as Error).message}`;
		}
	}

	async function test(which: 'on_press' | 'on_release' | 'off_press') {
		const a = tile?.[which];
		if (!a) return;
		err = msg = '';
		try {
			await api.run(a);
			msg = `Ran ${which}.`;
		} catch (e) {
			err = (e as Error).message;
		}
	}
</script>

<h1>Layout</h1>
<p class="muted">Drag-and-drop editing arrives in M4. For now: click a tile to edit its JSON and test its action.</p>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p style="color:var(--ok)">{msg}</p>{/if}

{#if cfg}
	<div class="row tabs">
		{#each cfg.pages as p, i (p.id)}
			<button class:primary={i === pageIdx} onclick={() => { pageIdx = i; selected = null; }}>{p.name}</button>
		{/each}
		<span style="flex:1"></span>
		<button onclick={() => (showRaw = !showRaw)}>{showRaw ? 'Hide' : 'Edit'} full config</button>
	</div>

	<div class="split">
		<div class="phone card" style="--cols:{cfg.cols};--rows:{cfg.rows}">
			{#each cfg.pages[pageIdx].tiles as t (t.id)}
				<button class="tile" class:sel={t.id === selected}
					style="grid-column:{t.x + 1}/span {t.w ?? 1};grid-row:{t.y + 1}/span {t.h ?? 1}"
					onclick={() => select(t)}>
					<span class="tlabel">{t.label || t.id}</span>
					<span class="tkind">{kindName(t.kind)}{t.bind ? ` · ${t.bind}` : ''}</span>
				</button>
			{/each}
		</div>

		<div class="card editor">
			{#if tile}
				<h2>Tile “{tile.id}”</h2>
				<textarea rows="16" bind:value={tileJson}></textarea>
				<div class="row" style="margin-top:10px;flex-wrap:wrap">
					<button class="primary" onclick={applyTile}>Save tile</button>
					{#if tile.on_press}<button onclick={() => test('on_press')}>Test press</button>{/if}
					{#if tile.on_release}<button onclick={() => test('on_release')}>Test release</button>{/if}
					{#if tile.off_press}<button onclick={() => test('off_press')}>Test off</button>{/if}
				</div>
			{:else}
				<p class="muted">Select a tile.</p>
				<h2 style="margin-top:20px">Action types</h2>
				<pre class="muted">launch   {'{'}target, args?{'}'}
hotkey   {'{'}keys: "ctrl+shift+t"{'}'}
type     {'{'}text{'}'}
delay    {'{'}ms{'}'}
multi    {'{'}actions: [...]{'}'}
volume   {'{'}target, set? | step?{'}'}
mute     {'{'}target, mute?{'}'}  (omit = toggle)
media    {'{'}cmd: "PlayPause"|"Next"|...{'}'}

targets: out:default, in:default, app:&lt;name&gt;
bind:    mute:&lt;target&gt;, volume:&lt;target&gt;</pre>
			{/if}
		</div>
	</div>

	{#if showRaw}
		<div class="card" style="margin-top:16px">
			<h2>config.json</h2>
			<textarea rows="28" bind:value={rawJson}></textarea>
			<div class="row" style="margin-top:10px">
				<button class="primary" onclick={applyRaw}>Validate &amp; save</button>
				<button onclick={load}>Revert</button>
			</div>
		</div>
	{/if}
{/if}

<style>
	.tabs { margin-bottom: 16px; }
	.split { display: grid; grid-template-columns: minmax(0, 1.4fr) minmax(300px, 1fr); gap: 16px; align-items: start; }
	.phone { display: grid; gap: 10px; aspect-ratio: calc(var(--cols) * 1.15) / var(--rows);
		grid-template-columns: repeat(var(--cols), 1fr); grid-template-rows: repeat(var(--rows), 1fr); }
	.tile { display: flex; flex-direction: column; align-items: flex-start; justify-content: space-between;
		text-align: left; padding: 12px; border-radius: 14px; background: var(--bg); min-height: 0; }
	.tile.sel { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
	.tlabel { font-weight: 650; }
	.tkind { font-size: 11px; color: var(--muted); }
	pre { font-size: 12px; margin: 0; white-space: pre-wrap; }
	@media (max-width: 900px) { .split { grid-template-columns: 1fr; } }
</style>
