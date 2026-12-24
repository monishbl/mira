<script lang="ts">
	import ActionEditor from '#lib/ActionEditor.svelte';
	import { ICONS, api, kindName, type Action, type CatalogItem, type Config, type LiveState, type Templates, type TileCfg } from '#lib/api.js';
	import { placeTile, type Box } from '#lib/grid.js';
	import { kindLabel, tileIcon } from '#lib/icons.js';
	import { categories, categoryIcon, categoryLabel, isApp, isSingle } from '#lib/categories.js';
	import { beforeNavigate } from '$app/navigation';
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
	/** The version `cfg` (and the text editor) shows: saving over a newer one is refused. */
	let rev = '';
	/** The control and the text as opened, to notice unsaved changes. */
	let draftWas = '';
	let rawWas = $state('');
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
			const r = await api.configRev();
			cfg = r.config;
			rev = r.rev;
			if (!rawDirty()) rawJson = rawWas = JSON.stringify(cfg, null, 2);
		} catch (e) {
			err = (e as Error).message;
		}
	}

	// ---- unsaved changes -----------------------------------------------------------------
	const rawDirty = () => showRaw && rawJson !== rawWas;
	const draftDirty = () => !!draft && JSON.stringify($state.snapshot(draft)) !== draftWas;
	const mayLeave = () => !(draftDirty() || rawDirty()) || confirm('Leave without saving your changes?');
	beforeNavigate((n) => {
		if (n.willUnload) {
			if (draftDirty() || rawDirty()) n.cancel(); // the browser asks
		} else if (!mayLeave()) n.cancel();
	});

	async function toggleRaw() {
		if (rawDirty() && !confirm('Close the text editor without saving your changes?')) return;
		showRaw = !showRaw;
		rawJson = rawWas;
		if (showRaw) await load(); // what's there now, not at page load
	}
	async function saveRaw() {
		try {
			const parsed = JSON.parse(rawJson);
			await api.saveConfig(parsed, rev);
			rawWas = rawJson;
			await run(Promise.resolve(), 'Saved.');
		} catch (e) {
			msg = '';
			err = (e as Error).message;
		}
	}

	// ---- earlier versions ----------------------------------------------------------------
	let backups = $state<string[] | null>(null);
	async function toggleBackups() {
		backups = backups ? null : await api.backups().then((b) => b.backups).catch(() => []);
	}
	const backupTime = (n: string) => {
		const m = n.match(/^config-(\d{4})(\d\d)(\d\d)-(\d\d)(\d\d)(\d\d)/);
		return m ? new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]).toLocaleString() : n;
	};
	async function restore(n: string) {
		if (!confirm(`Bring back all screens as they were on ${backupTime(n)}? Your sign-ins and other settings stay. The screens you have now are kept as an earlier version too.`)) return;
		await run(api.restore(n), 'Screens restored.');
		pageIdx = 0;
		closeInspector();
		backups = await api.backups().then((b) => b.backups).catch(() => null);
	}

	onMount(() => {
		load();
		api.catalog().then((c) => (catalog = c));
		const t = setInterval(async () => {
			live = await api.state().catch(() => live);
			// Pick up edits made on the phone, unless mid-edit here.
			if (drag || draft || showRaw) return;
			const fresh = await api.configRev().catch(() => null);
			if (fresh && fresh.rev !== rev && !(drag || draft || showRaw)) {
				cfg = fresh.config;
				rev = fresh.rev;
			}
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
	const edit = (e: Record<string, unknown> | 'Undo' | 'Redo', ok = '') => run(api.edit(form, e), ok);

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
		place(next);
	}
	function place(next: Box[] | null) {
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
		if (t.id === selected || (draftDirty() && !confirm('Drop your unsaved changes to this control?'))) return;
		selected = t.id;
		draft = structuredClone($state.snapshot(t));
		draftWas = JSON.stringify($state.snapshot(draft));
		err = msg = '';
	}
	function closeInspector() {
		selected = null;
		draft = null;
	}
	/** Arrow keys move a control (with Shift: resize it), Enter opens it. */
	function key(e: KeyboardEvent, t: TileCfg) {
		if (e.key === 'Enter' || e.key === ' ') {
			e.preventDefault();
			return select(t);
		}
		const d = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
		if (!d) return;
		e.preventDefault();
		const w = t.w ?? 1, h = t.h ?? 1;
		const [nx, ny, nw, nh] = e.shiftKey ? [t.x, t.y, w + d[0], h + d[1]] : [t.x + d[0], t.y + d[1], w, h];
		if (nx < 0 || ny < 0 || nw < 1 || nh < 1 || nx + nw > lay!.cols || ny + nh > lay!.rows) return;
		place(placeTile(boxes(), t.id, nx, ny, nw, nh, lay!.cols, lay!.rows));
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
		draftWas = JSON.stringify($state.snapshot(draft));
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

	// ---- Smart Stack members -----------------------------------------------------------
	// A stack holds widget kinds (not buttons), shown one at a time at the tile's size.
	const NOT_IN_STACK = ['Button', 'Toggle', 'Slider', 'Stack', 'Panel', 'Touchpad'];
	const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
	const stackable = $derived(
		catalog.filter((c, i) => !NOT_IN_STACK.includes(kindName(c.tile.kind)) && catalog.findIndex((d) => same(d.tile.kind, c.tile.kind)) === i)
	);
	const memberName = (k: unknown) => catalog.find((c) => same(c.tile.kind, k))?.name ?? kindLabel(kindName(k as TileCfg['kind']));
	const stackItems = () => ((draft?.kind as { Stack?: { items: unknown[] } }).Stack?.items ?? []);
	function moveMember(i: number, by: number) {
		const items = stackItems();
		const j = i + by;
		if (j < 0 || j >= items.length) return;
		[items[i], items[j]] = [items[j], items[i]];
	}
	let addMember = $state('');
	function addToStack() {
		const c = catalog.find((c) => c.id === addMember);
		if (c) stackItems().push(structuredClone($state.snapshot(c.tile.kind)));
		addMember = '';
	}

	// ---- screens & import/export ---------------------------------------------------------
	let appsText = $state('');
	$effect(() => {
		appsText = (page?.apps ?? []).join(', ');
	});
	/** Screens only: the rest of the config holds sign-ins (Home Assistant, Spotify…), which must not travel with a shared layout. */
	function exportConfig() {
		const c = $state.snapshot(cfg!) as Config;
		const blob = new Blob([JSON.stringify({ version: c.version, layouts: c.layouts }, null, 2)], { type: 'application/json' });
		const a = Object.assign(document.createElement('a'), { href: URL.createObjectURL(blob), download: 'mira-screens.json' });
		a.click();
		URL.revokeObjectURL(a.href);
	}
	async function importConfig(e: Event) {
		const file = (e.currentTarget as HTMLInputElement).files?.[0];
		if (!file) return;
		try {
			const parsed = JSON.parse(await file.text());
			if (!parsed.layouts?.phone) throw new Error("this file has no Mira screens in it");
			if (!confirm("Replace all your screens with the ones in this file? Buttons in it can run programs on this PC: only import files you trust. Your sign-ins and settings stay, and the current screens can be restored under “Earlier versions”.")) return;
			const now = await api.configRev();
			await run(api.saveConfig({ ...now.config, layouts: parsed.layouts }, now.rev), 'Imported. Phones update right away.');
		} catch (x) {
			err = `Import failed: ${(x as Error).message}`;
		} finally {
			(e.target as HTMLInputElement).value = '';
		}
	}
	// The gallery: Mira's widgets or apps & integrations, by category (as on the phone).
	let appsTab = $state(false);
	let search = $state('');
	const found = $derived(catalog.filter((i) => `${i.name} ${i.category}`.toLowerCase().includes(search.trim().toLowerCase())));
	const cats = $derived(categories(found, appsTab));
	const inCat = (c: string) => found.filter((i) => i.category === c);
	// The clock tile shows the time, as on the phone.
	let now = $state(new Date());
	onMount(() => {
		const t = setInterval(() => (now = new Date()), 15000);
		return () => clearInterval(t);
	});
	const hhmm = $derived(now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }));
	/** A tile's look on the board: what its kind is on the phone. */
	const look = (k: string) =>
		k === 'NowPlaying' || k === 'MusicView' ? 'music' : k === 'Weather' || k === 'WeatherView' ? 'sky' : k === 'Clock' ? 'clock' : 'plain';
</script>

<div class="head">
	<h1>Screens &amp; widgets</h1>
	<div class="row">
		<button onclick={() => edit('Undo', 'Undone.')}>↶ Undo</button>
		<button onclick={() => edit('Redo', 'Done again.')}>↷ Redo</button>
		<button onclick={toggleBackups}>{backups ? 'Close earlier versions' : 'Earlier versions'}</button>
		<button title="Your screens, without sign-ins. Buttons keep what they do, including any address or text you put in them." onclick={exportConfig}>⤓ Export</button>
		<label class="button">⤒ Import<input type="file" accept="application/json" onchange={importConfig} hidden /></label>
		<button onclick={toggleRaw}>{showRaw ? 'Close the text editor' : 'Edit as text'}</button>
	</div>
</div>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p class="ok">{msg}</p>{/if}

{#if backups}
	<div class="card" style="margin-bottom:16px">
		<h2>Earlier versions</h2>
		{#if !backups.length}<p class="muted">None yet. Mira keeps one each time something changes.</p>{/if}
		<div class="versions">
			{#each backups as b (b)}
				<div class="row member"><span class="grow">{backupTime(b)}</span><button onclick={() => restore(b)}>Restore</button></div>
			{/each}
		</div>
	</div>
{/if}

{#if cfg && lay && page}
	<div class="row tabs">
		{#each ['phone', 'tablet'] as f (f)}
			<button class:primary={f === form} onclick={() => { if (!mayLeave()) return; form = f; pageIdx = 0; closeInspector(); }}>
				{f === 'phone' ? 'Phone' : 'Tablet'}
			</button>
		{/each}
		{#if !ownLayout}
			<span class="muted">Tablets use the phone layout.</span>
			<button onclick={() => { const n = structuredClone($state.snapshot(cfg!)); n.layouts[form] = structuredClone(n.layouts.phone); run(api.saveConfig(n, rev), 'Tablets now have their own layout.'); }}>
				Give tablets their own layout
			</button>
		{/if}
		<span class="grow"></span>
		{#if live?.focus}<span class="muted">App in front: <b>{live.focus.app}</b></span>{/if}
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
			<button class:primary={i === pageIdx} onclick={() => { if (!mayLeave()) return; pageIdx = i; closeInspector(); }}>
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
					{@const k = kindName(t.kind)}
					<div
						class="tile"
						class:sel={t.id === selected}
						class:dragging={drag?.id === t.id}
						class:round={b.w === 1 && b.h === 1 && (t.kind === 'Button' || t.kind === 'Toggle' || t.kind === 'Touchpad')}
						style="left:{(b.x / lay.cols) * 100}%;top:{(b.y / lay.rows) * 100}%;width:{(b.w / lay.cols) * 100}%;height:{(b.h / lay.rows) * 100}%"
						onpointerdown={(e) => down(e, t, false)}
						onpointermove={(e) => move(e, t)}
						onpointerup={(e) => up(e, t)}
						onkeydown={(e) => key(e, t)}
						aria-label={`${t.label || kindLabel(k)}, ${kindLabel(k)}`}
						role="button"
						tabindex="0"
					>
						<div class="inner {look(k)}" title={`${t.label || kindLabel(k)} · ${kindLabel(k)}`}>
							<span class="mi ticon">{tileIcon(k, t.icon)}</span>
							{#if look(k) === 'clock' && !(b.w === 1 && b.h === 1)}
								<span class="time">{hhmm}</span>
							{/if}
							<span class="tlabel" class:hide={look(k) === 'clock' && !(b.w === 1 && b.h === 1)}>{t.label || kindLabel(k)}</span>
							<span class="tkind" class:hide={look(k) === 'clock'}>{kindLabel(k)}{t.parts?.length ? ` · ${t.parts.length} buttons` : ''}</span>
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
				<p class="muted">Type: {kindLabel(kindName(draft.kind))}</p>
				{#if draft.kind === 'Toggle' || draft.kind === 'Slider'}
					<label>
						{draft.kind === 'Slider' ? 'Controls' : 'Lights up when'}
						<select bind:value={draft.bind}>
							{#each bindOptions as o (o.v)}<option value={o.v}>{o.l}</option>{/each}
						</select>
					</label>
				{/if}
				{#if kindName(draft.kind) === 'Stack'}
					<div class="act">
						<b>Widgets in this stack</b>
						<p class="muted small">Swipe up and down between them on the phone. With Auto-rotate on (phone Settings → Widgets), it turns by itself to what matters: an AI question, a meeting, a failing check or the music.</p>
						{#each stackItems() as m, i (i)}
							<div class="row member">
								<span class="grow">{memberName(m)}</span>
								<button aria-label="Move up" disabled={i === 0} onclick={() => moveMember(i, -1)}>↑</button>
								<button aria-label="Move down" disabled={i === stackItems().length - 1} onclick={() => moveMember(i, 1)}>↓</button>
								<button disabled={stackItems().length <= 1} onclick={() => stackItems().splice(i, 1)}>Remove</button>
							</div>
						{/each}
						<div class="row">
							<select bind:value={addMember} onchange={addToStack}>
								<option value="">+ Add a widget…</option>
								{#each stackable as c (c.id)}<option value={c.id}>{c.name} ({c.category})</option>{/each}
							</select>
						</div>
					</div>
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
					<button onclick={() => { edit({ Remove: { tile: draft!.id } }, 'Removed. Undo brings it back.'); closeInspector(); }}>Delete control</button>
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
					<button disabled={lay.pages.length <= 1} onclick={() => { if (!confirm(`Delete “${page.name}” and its ${page.tiles.length} controls?`)) return; edit({ RemovePage: { page: page.id } }, 'Screen deleted. Undo brings it back.'); pageIdx = 0; }}>Delete screen</button>
				</div>

				<div class="addhead">
					<h2>Add a control</h2>
					<div class="seg" role="tablist">
						<button role="tab" class:on={!appsTab} aria-selected={!appsTab} onclick={() => (appsTab = false)}>Widgets</button>
						<button role="tab" class:on={appsTab} aria-selected={appsTab} onclick={() => (appsTab = true)}>Apps</button>
					</div>
				</div>
				{#if appsTab && !cats.length}
					<p class="muted small">No apps connected yet. Set them up under Integrations.</p>
				{/if}
				<input type="text" placeholder="Search controls…" aria-label="Search controls" bind:value={search} />
				{#each cats as cat (cat)}
					{@const items = inCat(cat)}
					{@const panels = isApp(cat) ? items.filter((i) => !isSingle(i)) : items}
					{@const singles = isApp(cat) ? items.filter(isSingle) : []}
					<div class="cat"><span class="mi">{categoryIcon(cat)}</span>{categoryLabel(cat)}<span class="count">{items.length}</span></div>
					{#each [[panels, panels.length && singles.length ? 'Panel · all its controls in one tile' : ''], [singles, panels.length && singles.length ? 'Single tiles' : '']] as [list, sub], gi (gi)}
						{@const l = list as typeof items}
						{#if l.length}
							{#if sub}<p class="sub">{sub}</p>{/if}
							<div class="gallery">
								{#each l as c (c.id)}
									<button class="gi" onclick={() => edit({ Add: { page: page.id, catalog: c.id, at: null } }, `Added ${c.name}.`)}>
										<span class="mi">{tileIcon(kindName(c.tile.kind), c.tile.icon)}</span>{c.name}<span class="size">{c.w}×{c.h}</span>
									</button>
								{/each}
							</div>
						{/if}
					{/each}
				{/each}
			{/if}
		</aside>
	</div>

	{#if showRaw}
		<div class="card" style="margin-top:16px">
			<h2>All screens as text (for experts)</h2>
			<textarea rows="28" bind:value={rawJson}></textarea>
			<div class="row" style="margin-top:10px">
				<button class="primary" onclick={saveRaw}>Check &amp; save</button>
				<button onclick={() => { rawJson = rawWas; load(); }}>Revert</button>
			</div>
		</div>
	{/if}
{/if}

<style>
	.versions { max-height: 260px; overflow-y: auto; }
	.member { padding: 4px 0; border-bottom: 1px solid var(--hairline); }
	.head { display: flex; align-items: center; justify-content: space-between; }
	.head h1 { margin: 0; }
	.row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
	.grow { flex: 1; }
	.tabs { margin: 12px 0; }
	.ok { color: var(--ok); }
	.split { display: grid; grid-template-columns: minmax(0, 1.7fr) minmax(320px, 1fr); gap: 16px; align-items: start; }
	.stage { background: #000; box-shadow: inset 0 0 0 1px var(--hairline); padding: 18px; }
	.grid { position: relative; width: 100%; aspect-ratio: calc(var(--cols) * 1.25) / var(--rows); touch-action: none; user-select: none; }
	.cell { position: absolute; width: calc(100% / var(--cols)); height: calc(100% / var(--rows)); box-sizing: border-box; padding: 5px; }
	.cell::after { content: ''; display: block; height: 100%; border: 1px dashed rgb(255 255 255 / 0.07); border-radius: 16px; }
	.tile { position: absolute; padding: 5px; box-sizing: border-box; cursor: grab; transition: left .18s, top .18s, width .18s, height .18s; }
	.tile.dragging { transition: none; z-index: 2; cursor: grabbing; opacity: .9; }
	/* As the phone draws them: near-black widgets, music and weather in colour. */
	.inner {
		position: relative; height: 100%; border-radius: 22px; padding: 12px 13px; color: #fff; display: flex; flex-direction: column;
		justify-content: flex-end; gap: 1px; overflow: hidden;
		background: linear-gradient(180deg, var(--surface-top), var(--surface));
		box-shadow: inset 0 1px 0 var(--sheen), 0 0 0 1px rgb(255 255 255 / 0.04);
		transition: box-shadow .18s var(--ease), transform .18s var(--ease);
	}
	.inner.music { background: radial-gradient(120% 90% at 20% 10%, #6b4bd8 0%, #3a2a7a 45%, #140f26 100%); }
	.inner.sky { background: linear-gradient(180deg, #2f7fd6 0%, #1d5aa8 55%, #12396e 100%); }
	.inner.clock { background: radial-gradient(90% 90% at 50% 0%, #1d1d21, #08080a); }
	.ticon { position: absolute; top: 12px; left: 13px; font-size: 20px; color: var(--ink2); }
	.time { position: absolute; inset: 0; display: grid; place-items: center; font-size: clamp(22px, 4vw, 52px); font-weight: 300; letter-spacing: -0.03em; color: #fff; }
	.hide { display: none; }
	.round { display: flex; align-items: center; justify-content: center; }
	.round .inner {
		border-radius: 999px; align-items: center; justify-content: center; text-align: center; aspect-ratio: 1; height: 100%; width: auto; padding: 6px;
		background: linear-gradient(180deg, #2a2a2e, #1c1c1f);
	}
	.round .ticon { position: static; font-size: 24px; color: #fff; }
	.round .tlabel { font-size: 10px; white-space: normal; line-height: 1.15; color: var(--ink3); font-weight: 500; }
	.round .tkind { display: none; }
	.tile:hover .inner { transform: scale(0.985); }
	.tile.sel .inner { box-shadow: 0 0 0 2px #fff, 0 0 24px rgb(255 255 255 / 0.18); }
	.tlabel { font-weight: 600; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; position: relative; }
	.tkind { font-size: 11px; color: var(--ink3); position: relative; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
	.handle { position: absolute; right: 0; bottom: 0; width: 18px; height: 18px; border-radius: 50%; background: #fff; box-shadow: 0 1px 4px #0008; cursor: nwse-resize; opacity: 0; transition: opacity .15s; }
	.tile:hover .handle, .tile.sel .handle { opacity: 1; }
	.hint { margin: 10px 4px 0; font-size: 12px; }
	.side { display: flex; flex-direction: column; gap: 12px; max-height: 80vh; overflow: auto; }
	.side h2 { margin: 0; }
	label { display: flex; flex-direction: column; gap: 6px; font-size: 13px; color: var(--ink3); }
	.act { display: flex; flex-direction: column; gap: 8px; padding-top: 10px; border-top: 1px solid var(--hairline); }
	.addhead { display: flex; align-items: center; justify-content: space-between; margin-top: 18px; }
	.addhead h2 { margin: 0; }
	.seg { display: flex; gap: 2px; padding: 3px; border-radius: 99px; background: var(--surface-low); box-shadow: inset 0 0 0 1px var(--hairline); }
	.seg button { padding: 7px 14px; background: transparent; box-shadow: none; color: var(--ink2); font-size: 12.5px; }
	.seg button.on { background: #fff; color: #000; }
	.cat { display: flex; align-items: center; gap: 8px; margin: 14px 0 2px; font-size: 15px; font-weight: 700; color: var(--ink); }
	.cat .mi { font-size: 18px; color: var(--ink2); }
	.count { font-size: 12px; font-weight: 500; color: var(--ink4); }
	.sub { margin: 4px 0 0; font: 500 10.5px/1.4 'JetBrains Mono', monospace; letter-spacing: .1em; text-transform: uppercase; color: var(--ink3); }
	.gallery { display: flex; flex-wrap: wrap; gap: 6px; }
	.gi { font-size: 12.5px; display: inline-flex; align-items: center; gap: 6px; padding: 8px 12px 8px 10px; }
	.gi .mi { font-size: 16px; color: var(--ink2); }
	.size { color: var(--ink4); font-weight: 500; }
	@media (max-width: 1000px) { .split { grid-template-columns: 1fr; } }
</style>
