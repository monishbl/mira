<script lang="ts">
	import ActionEditor from '#lib/ActionEditor.svelte';
	import { ICONS, api, kindName, type Action, type CatalogItem, type Config, type LiveState, type Templates, type TileCfg } from '#lib/api.js';
	import { placeTile, type Box } from '#lib/grid.js';
	import { onMount } from 'svelte';

	let cfg = $state<Config | null>(null);
	let form = $state('phone');
	let pageIdx = $state(0);
	let catalog = $state<CatalogItem[]>([]);
	let live = $state<LiveState | null>(null);
	let selected = $state<string | null>(null);
	let draft = $state<TileCfg | null>(null);
	let msg = $state('');
	let err = $state('');
	let showRaw = $state(false);
	let rawJson = $state('');
	let gridEl = $state<HTMLDivElement>();

	const lay = $derived(cfg ? (cfg.layouts[form] ?? cfg.layouts['phone']) : null);
	const ownLayout = $derived(!!cfg?.layouts[form]);
	const page = $derived(lay?.pages[Math.min(pageIdx, (lay?.pages.length ?? 1) - 1)] ?? null);
	const targets = $derived(
		live
			? [...live.audio.outputs, ...live.audio.inputs, ...live.audio.apps].map((s) => ({ id: s.id, label: s.label }))
			: []
	);

	async function load() {
		try {
			cfg = await api.config();
			rawJson = JSON.stringify(cfg, null, 2);
		} catch (e) {
			err = (e as Error).message;
		}
	}

	onMount(() => {
		load();
		api.catalog().then((c) => (catalog = c));
		const t = setInterval(async () => {
			live = await api.state().catch(() => live);
			// Pick up edits made on the phone, unless mid-edit here.
			if (drag || draft || showRaw) return;
			const fresh = await api.config().catch(() => null);
			if (fresh && JSON.stringify(fresh) !== JSON.stringify($state.snapshot(cfg))) cfg = fresh;
		}, 1500);
		return () => clearInterval(t);
	});

	// Starter home screens (Streaming, Coding…): replace the home screen's
	// widgets after a confirmation; the old layout is kept for undo.
	let templates = $state<Templates | null>(null);
	const loadTemplates = async () => (templates = await api.templates().catch(() => null));
	onMount(loadTemplates);
	async function applyTemplate(id: string, name: string, about: string) {
		if (!confirm(`Use the “${name}” template? (${about})\n\nThe ${form}'s home screen widgets are replaced. The current layout is kept, so you can undo.`)) return;
		await run(api.applyTemplate(id, form), `“${name}” applied. Undo brings the old home screen back.`);
		pageIdx = 0;
		loadTemplates();
	}
	async function undoTemplate() {
		if (!confirm(`Bring back the ${form}'s home screen from before the last template?`)) return;
		await run(api.undoTemplate(form), 'Home screen restored.');
		loadTemplates();
	}

	async function run<T>(p: Promise<T>, ok = '') {
		err = msg = '';
		try {
			await p;
			msg = ok;
			await load();
		} catch (e) {
			err = (e as Error).message;
		}
	}
	const edit = (e: Record<string, unknown>, ok = '') => run(api.edit(form, e), ok);

	// ---- drag & resize -------------------------------------------------------------------
	let drag = $state<{ id: string; resize: boolean; sx: number; sy: number; moved: boolean } | null>(null);
	let preview = $state<Box[] | null>(null);

	function target(t: TileCfg, e: PointerEvent): [number, number, number, number] {
		const r = gridEl!.getBoundingClientRect();
		const cw = r.width / lay!.cols, ch = r.height / lay!.rows;
		const dx = Math.round((e.clientX - drag!.sx) / cw), dy = Math.round((e.clientY - drag!.sy) / ch);
		const w = t.w ?? 1, h = t.h ?? 1;
		return drag!.resize
			? [t.x, t.y, Math.max(1, Math.min(lay!.cols - t.x, w + dx)), Math.max(1, Math.min(lay!.rows - t.y, h + dy))]
			: [Math.max(0, Math.min(lay!.cols - w, t.x + dx)), Math.max(0, Math.min(lay!.rows - h, t.y + dy)), w, h];
	}
	const boxes = () => page!.tiles.map((t) => ({ id: t.id, x: t.x, y: t.y, w: t.w ?? 1, h: t.h ?? 1 }));

	function down(e: PointerEvent, t: TileCfg, resize: boolean) {
		e.stopPropagation();
		(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
		drag = { id: t.id, resize, sx: e.clientX, sy: e.clientY, moved: false };
	}
	function move(e: PointerEvent, t: TileCfg) {
		if (!drag || drag.id !== t.id) return;
		if (Math.hypot(e.clientX - drag.sx, e.clientY - drag.sy) > 4) drag.moved = true;
		const [x, y, w, h] = target(t, e);
		preview = placeTile(boxes(), t.id, x, y, w, h, lay!.cols, lay!.rows) ?? preview;
	}
	function up(e: PointerEvent, t: TileCfg) {
		if (!drag || drag.id !== t.id) return;
		const wasMoved = drag.moved;
		const [x, y, w, h] = target(t, e);
		const next = wasMoved ? placeTile(boxes(), t.id, x, y, w, h, lay!.cols, lay!.rows) : null;
		drag = null;
		preview = null;
		if (!wasMoved) return select(t);
		if (!next) return void (err = 'No room there.');
		const changed = next.filter((n) => {
			const o = page!.tiles.find((p) => p.id === n.id)!;
			return o.x !== n.x || o.y !== n.y || (o.w ?? 1) !== n.w || (o.h ?? 1) !== n.h;
		});
		if (changed.length) edit({ Place: { page: page!.id, tiles: changed.map((c) => ({ tile: c.id, ...c, id: undefined })) } });
	}
	const shown = (t: TileCfg) => preview?.find((p) => p.id === t.id) ?? { x: t.x, y: t.y, w: t.w ?? 1, h: t.h ?? 1 };

	// ---- inspector -----------------------------------------------------------------------
	function select(t: TileCfg) {
		selected = t.id;
		draft = structuredClone($state.snapshot(t));
		err = msg = '';
	}
	function closeInspector() {
		selected = null;
		draft = null;
	}
	const bindOptions = $derived([
		{ v: '', l: 'None' },
		...[{ id: 'out:default', label: 'Default output' }, { id: 'in:default', label: 'Default microphone' }, ...targets].flatMap((t) =>
			draft?.kind === 'Slider'
				? [{ v: `volume:${t.id}`, l: `Volume · ${t.label}` }]
				: [{ v: `mute:${t.id}`, l: `Muted · ${t.label}` }]
		)
	]);
	async function saveTile() {
		if (!draft) return;
		const t = $state.snapshot(draft) as TileCfg;
		if (!t.bind) delete t.bind;
		await run(api.putTile(form, t), 'Saved. Phones update right away.');
		closeInspector();
	}
	async function test(which: 'on_press' | 'on_release' | 'off_press') {
		const a = draft?.[which];
		if (a) await run(api.run($state.snapshot(a) as Action), `Ran ${which.replace('_', ' ')}.`);
	}
	const NEW_ACTION: Action = { type: 'hotkey', keys: '' };

	// ---- screens & import/export ---------------------------------------------------------
	let appsText = $state('');
	$effect(() => {
		appsText = (page?.apps ?? []).join(', ');
	});
	function exportConfig() {
		const blob = new Blob([JSON.stringify(cfg, null, 2)], { type: 'application/json' });
		const a = Object.assign(document.createElement('a'), { href: URL.createObjectURL(blob), download: 'mira-config.json' });
		a.click();
		URL.revokeObjectURL(a.href);
	}
	async function importConfig(e: Event) {
		const file = (e.currentTarget as HTMLInputElement).files?.[0];
		if (!file) return;
		try {
			const parsed = JSON.parse(await file.text());
			await run(api.saveConfig(parsed), 'Imported. Phones update right away.');
		} catch (x) {
			err = `Import failed: ${(x as Error).message}`;
		}
	}
	const byCat = $derived(
		catalog.reduce<Record<string, CatalogItem[]>>((m, c) => ((m[c.category] ??= []).push(c), m), {})
	);
</script>

<div class="head">
	<h1>Layout</h1>
	<div class="row">
		<button onclick={exportConfig}>⤓ Export</button>
		<label class="btn">⤒ Import<input type="file" accept="application/json" onchange={importConfig} hidden /></label>
		<button onclick={() => (showRaw = !showRaw)}>{showRaw ? 'Hide' : 'Edit'} JSON</button>
	</div>
</div>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p class="ok">{msg}</p>{/if}

{#if cfg && lay && page}
	<div class="row tabs">
		{#each ['phone', 'tablet'] as f (f)}
			<button class:primary={f === form} onclick={() => { form = f; pageIdx = 0; closeInspector(); }}>
				{f === 'phone' ? 'Phone' : 'Tablet'}
			</button>
		{/each}
		{#if !ownLayout}
			<span class="muted">Tablets use the phone layout.</span>
			<button onclick={() => { const n = structuredClone($state.snapshot(cfg!)); n.layouts[form] = structuredClone(n.layouts.phone); run(api.saveConfig(n), 'Tablets now have their own layout.'); }}>
				Give tablets their own layout
			</button>
		{/if}
		<span class="grow"></span>
		{#if live?.focus}<span class="muted">Focused on this PC: <b>{live.focus.app}</b></span>{/if}
	</div>

	{#if templates}
		<div class="row tabs">
			<span class="muted">Start from a template:</span>
			{#each templates.templates as t (t.id)}
				<button title={t.about} onclick={() => applyTemplate(t.id, t.name, t.about)}>{t.name}</button>
			{/each}
			{#if templates.backup[form]}
				<button onclick={undoTemplate}>↶ Undo template</button>
			{/if}
		</div>
	{/if}

	<div class="row tabs">
		{#each lay.pages as p, i (p.id)}
			<button class:primary={i === pageIdx} onclick={() => { pageIdx = i; closeInspector(); }}>
				{p.name}{p.apps?.length ? ' 🔗' : ''}
			</button>
		{/each}
		<button onclick={() => edit({ AddPage: { name: `Screen ${lay.pages.length + 1}` } }, 'Screen added.')}>+ Screen</button>
	</div>

	<div class="split">
		<div class="stage card">
			<div class="grid" bind:this={gridEl} style="--cols:{lay.cols};--rows:{lay.rows}">
				{#each Array(lay.cols * lay.rows) as _, i (i)}
					<div class="cell" style="left:{((i % lay.cols) / lay.cols) * 100}%;top:{(Math.floor(i / lay.cols) / lay.rows) * 100}%"></div>
				{/each}
				{#each page.tiles as t (t.id)}
					{@const b = shown(t)}
					<div
						class="tile"
						class:sel={t.id === selected}
						class:dragging={drag?.id === t.id}
						class:round={b.w === 1 && b.h === 1 && (t.kind === 'Button' || t.kind === 'Toggle' || t.kind === 'Touchpad')}
						style="left:{(b.x / lay.cols) * 100}%;top:{(b.y / lay.rows) * 100}%;width:{(b.w / lay.cols) * 100}%;height:{(b.h / lay.rows) * 100}%"
						onpointerdown={(e) => down(e, t, false)}
						onpointermove={(e) => move(e, t)}
						onpointerup={(e) => up(e, t)}
						role="button"
						tabindex="0"
					>
						<div class="inner">
							<span class="tlabel">{t.label || kindName(t.kind)}</span>
							<span class="tkind">{kindName(t.kind)}{t.parts?.length ? ` · ${t.parts.length} buttons` : ''}{t.on_press ? ' · ⚡' : ''}</span>
						</div>
						<span
							class="handle"
							title="Resize"
							onpointerdown={(e) => down(e, t, true)}
							onpointermove={(e) => move(e, t)}
							onpointerup={(e) => up(e, t)}
							role="presentation"
						></span>
					</div>
				{/each}
			</div>
			<p class="muted hint">Drag to move · corner to resize · click to set up what it does. Phones update live.</p>
		</div>

		<aside class="card side">
			{#if draft}
				<div class="row"><h2>Control</h2><span class="grow"></span><button onclick={closeInspector}>✕</button></div>
				<label>Label <input type="text" bind:value={draft.label} /></label>
				<label>
					Icon
					<select bind:value={draft.icon}>
						<option value={null}>Default</option>
						{#each ICONS as i (i)}<option value={i}>{i}</option>{/each}
					</select>
				</label>
				<p class="muted">Kind: {kindName(draft.kind)}</p>
				{#if draft.kind === 'Toggle' || draft.kind === 'Slider'}
					<label>
						{draft.kind === 'Slider' ? 'Controls' : 'Lights up when'}
						<select bind:value={draft.bind}>
							{#each bindOptions as o (o.v)}<option value={o.v}>{o.l}</option>{/each}
						</select>
					</label>
				{/if}
				{#if draft.kind === 'Button' || draft.kind === 'Toggle'}
					{#each [['on_press', draft.kind === 'Toggle' && !draft.bind ? 'When turned on' : 'On press'], ['on_release', 'On release (hold actions, push-to-talk)'], ...(draft.kind === 'Toggle' && !draft.bind ? [['off_press', 'When turned off']] : [])] as [key, title] (key)}
						{@const k = key as 'on_press' | 'on_release' | 'off_press'}
						<div class="act">
							<div class="row">
								<b>{title}</b><span class="grow"></span>
								{#if draft[k]}
									<button onclick={() => test(k)}>▶ Test</button>
									<button onclick={() => (draft![k] = undefined)}>Remove</button>
								{:else}
									<button onclick={() => (draft![k] = structuredClone(NEW_ACTION))}>+ Add</button>
								{/if}
							</div>
							{#if draft[k]}<ActionEditor bind:action={draft[k] as Action} {targets} />{/if}
						</div>
					{/each}
				{/if}
				<div class="row">
					<button class="primary" onclick={saveTile}>Save</button>
					<button onclick={() => { edit({ Remove: { tile: draft!.id } }, 'Removed.'); closeInspector(); }}>Delete control</button>
				</div>
			{:else}
				<h2>Screen</h2>
				<label>
					Name
					<input type="text" value={page.name} onchange={(e) => edit({ RenamePage: { page: page.id, name: (e.currentTarget as HTMLInputElement).value } })} />
				</label>
				<label>
					Show automatically when these apps are focused
					<input type="text" placeholder="e.g. firefox, code, obs" bind:value={appsText}
						onchange={() => edit({ SetPageApps: { page: page.id, apps: appsText.split(',').map((a) => a.trim()).filter(Boolean) } }, 'Saved.')} />
				</label>
				{#if live?.focus}
					<button onclick={() => edit({ SetPageApps: { page: page.id, apps: [...new Set([...(page.apps ?? []), live!.focus!.app])] } }, 'Linked.')}>
						Link “{live.focus.app}” (focused now)
					</button>
				{/if}
				<div class="row">
					<button disabled={pageIdx === 0} onclick={() => { edit({ MovePage: { page: page.id, index: pageIdx - 1 } }); pageIdx--; }}>← Move</button>
					<button disabled={pageIdx === lay.pages.length - 1} onclick={() => { edit({ MovePage: { page: page.id, index: pageIdx + 1 } }); pageIdx++; }}>Move →</button>
					<button disabled={lay.pages.length <= 1} onclick={() => { edit({ RemovePage: { page: page.id } }, 'Screen deleted.'); pageIdx = 0; }}>Delete screen</button>
				</div>

				<h2 style="margin-top:20px">Add a control</h2>
				{#each Object.entries(byCat) as [cat, items] (cat)}
					<p class="cat">{cat}</p>
					<div class="gallery">
						{#each items as c (c.id)}
							<button class="gi" onclick={() => edit({ Add: { page: page.id, catalog: c.id, at: null } }, `Added ${c.name}.`)}>
								{c.name}<span class="muted"> {c.w}×{c.h}</span>
							</button>
						{/each}
					</div>
				{/each}
			{/if}
		</aside>
	</div>

	{#if showRaw}
		<div class="card" style="margin-top:16px">
			<h2>config.json</h2>
			<textarea rows="28" bind:value={rawJson}></textarea>
			<div class="row" style="margin-top:10px">
				<button class="primary" onclick={() => { try { run(api.saveConfig(JSON.parse(rawJson)), 'Saved.'); } catch (e) { err = (e as Error).message; } }}>Validate &amp; save</button>
				<button onclick={load}>Revert</button>
			</div>
		</div>
	{/if}
{/if}

<style>
	.head { display: flex; align-items: center; justify-content: space-between; }
	.head h1 { margin: 0; }
	.row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
	.grow { flex: 1; }
	.tabs { margin: 12px 0; }
	.ok { color: var(--ok); }
	.btn { border: 1px solid var(--line); background: var(--panel); border-radius: 8px; padding: 6px 12px; cursor: pointer; }
	.split { display: grid; grid-template-columns: minmax(0, 1.7fr) minmax(320px, 1fr); gap: 16px; align-items: start; }
	.stage { background: #000; border-color: #222; }
	.grid { position: relative; width: 100%; aspect-ratio: calc(var(--cols) * 1.25) / var(--rows); touch-action: none; user-select: none; }
	.cell { position: absolute; width: calc(100% / var(--cols)); height: calc(100% / var(--rows)); box-sizing: border-box; padding: 5px; }
	.cell::after { content: ''; display: block; height: 100%; border: 1px dashed #2a2a2e; border-radius: 12px; }
	.tile { position: absolute; padding: 5px; box-sizing: border-box; cursor: grab; transition: left .18s, top .18s, width .18s, height .18s; }
	.tile.dragging { transition: none; z-index: 2; cursor: grabbing; opacity: .9; }
	.inner { height: 100%; background: #1c1c1e; border-radius: 18px; padding: 10px; color: #fff; display: flex; flex-direction: column; justify-content: space-between; overflow: hidden; border: 2px solid transparent; }
	.round { display: flex; align-items: center; justify-content: center; }
	.round .inner { border-radius: 999px; align-items: center; justify-content: center; text-align: center; aspect-ratio: 1; height: 100%; width: auto; padding: 6px; }
	.round .tlabel { font-size: 11px; white-space: normal; line-height: 1.15; }
	.round .tkind { display: none; }
	.tile.sel .inner { border-color: var(--accent); }
	.tlabel { font-weight: 650; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
	.tkind { font-size: 11px; color: #9a9aa3; }
	.handle { position: absolute; right: 0; bottom: 0; width: 18px; height: 18px; border-radius: 50%; background: #fff; box-shadow: 0 1px 4px #0008; cursor: nwse-resize; opacity: 0; transition: opacity .15s; }
	.tile:hover .handle, .tile.sel .handle { opacity: 1; }
	.hint { margin: 10px 4px 0; font-size: 12px; }
	.side { display: flex; flex-direction: column; gap: 12px; max-height: 80vh; overflow: auto; }
	.side h2 { margin: 0; }
	label { display: flex; flex-direction: column; gap: 4px; font-size: 13px; color: var(--muted); }
	label input, label select { font: inherit; padding: 7px 9px; border-radius: 8px; border: 1px solid var(--line); background: var(--bg); color: var(--text); }
	.act { display: flex; flex-direction: column; gap: 8px; padding-top: 8px; border-top: 1px solid var(--line); }
	.cat { margin: 6px 0 0; font-size: 11px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); font-weight: 700; }
	.gallery { display: flex; flex-wrap: wrap; gap: 6px; }
	.gi { font-size: 12.5px; }
	@media (max-width: 1000px) { .split { grid-template-columns: 1fr; } }
</style>
