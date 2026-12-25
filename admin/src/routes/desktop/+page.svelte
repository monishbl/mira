<script lang="ts">
	import { onMount } from 'svelte';

	type Snippet = { id: string; name: string; text: string; paste_keys?: string };
	type Focus = { id: string; name: string; dnd: boolean; close_apps: string[]; power: string; keep_awake: boolean };
	type Slot = { app: string; x: number; y: number; w: number; h: number; space?: string };
	type Layout = { id: string; name: string; slots: Slot[] };
	type Output = { output: string; mode: string; position: string; scale: number; transform: number; disabled: boolean };
	type Display = { id: string; name: string; outputs: Output[] };
	type Presenter = { next: string; prev: string; black: string; start: string; end: string };
	type Cfg = {
		snippets?: Snippet[];
		focus_profiles?: Focus[];
		layouts?: Layout[];
		displays?: Display[];
		presenter?: Presenter;
		clipboard_history?: boolean | null;
		screenshot_dir?: string;
	};
	type Support = { feature: string; ok: boolean; note: string };
	type GnomeExt = { uuid: string; installed: boolean; live: boolean; outdated?: boolean };
	type Status = {
		compositor: string;
		compositor_id?: string;
		support?: Support[];
		gnome_extension?: GnomeExt | null;
		abilities: { window_list: boolean; spaces: boolean; snap: boolean; layouts: boolean; display_setups: boolean };
		tools: Record<string, boolean>;
		ddc: { ddcutil: boolean; i2c_dev: boolean; i2c_access: boolean; in_i2c_group: boolean };
		displays: { target: string; name: string; value: number | null }[];
		screens?: { name: string; connector: string; target: string | null; how: string; why: string }[];
		power: { active: string; available: string[] } | null;
		focus: string | null;
		keep_awake: boolean;
		config: Cfg;
	};

	let st = $state<Status | null>(null);
	let snippets = $state<Snippet[]>([]);
	let focus = $state<Focus[]>([]);
	let layouts = $state<Layout[]>([]);
	let displays = $state<Display[]>([]);
	let presenter = $state<Presenter>({ next: 'right', prev: 'left', black: 'b', start: 'f5', end: 'escape' });
	let clipboardOn = $state(true);
	let shotDir = $state('');
	let dirty = $state(false);
	let msg = $state('');
	let err = $state('');
	let detecting = $state(false);

	async function load() {
		const s: Status = await fetch('/api/desktop').then((r) => r.json());
		st = s;
		const c = s.config ?? {};
		snippets = c.snippets ?? [];
		focus = (c.focus_profiles ?? []).map((f) => ({ ...f, close_apps: f.close_apps ?? [], power: f.power ?? '', dnd: f.dnd ?? true, keep_awake: f.keep_awake ?? false }));
		layouts = c.layouts ?? [];
		displays = c.displays ?? [];
		if (c.presenter) presenter = { ...presenter, ...c.presenter };
		clipboardOn = c.clipboard_history !== false;
		shotDir = c.screenshot_dir ?? '';
		dirty = false;
	}
	onMount(load);

	const touch = () => (dirty = true);

	async function save() {
		err = msg = '';
		const body: Cfg = {
			snippets: $state.snapshot(snippets),
			focus_profiles: $state.snapshot(focus),
			layouts: $state.snapshot(layouts),
			displays: $state.snapshot(displays),
			presenter: $state.snapshot(presenter),
			clipboard_history: clipboardOn ? null : false,
			screenshot_dir: shotDir.trim()
		};
		const r = await fetch('/api/desktop', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
		const d = await r.json();
		if (d.error) err = d.error;
		else {
			msg = 'Saved. New tiles are in the phone gallery (Desktop, Power & focus, Tools).';
			await load();
		}
	}

	async function captureLayout(l: Layout) {
		const slots: Slot[] = await fetch('/api/desktop/capture-layout', { method: 'POST' }).then((r) => r.json());
		if (!slots.length) err = 'No windows on the focused workspace.';
		else {
			l.slots = slots;
			touch();
		}
	}
	async function captureDisplays(d: Display) {
		d.outputs = await fetch('/api/desktop/capture-displays', { method: 'POST' }).then((r) => r.json());
		touch();
	}
	async function detect() {
		detecting = true;
		await fetch('/api/desktop/detect-displays', { method: 'POST' }).catch(() => {});
		detecting = false;
		load();
	}
	const half = (app: string, x: number): Slot => ({ app, x, y: 0, w: 0.5, h: 1 });

	// GNOME: the optional window bridge extension, only on request.
	let extBusy = $state(false);
	async function gnomeExtension(install: boolean) {
		err = msg = '';
		extBusy = true;
		const r = await fetch('/api/desktop/gnome-extension', { method: install ? 'POST' : 'DELETE' });
		const d = await r.json().catch(() => ({}));
		extBusy = false;
		if (d.error) err = d.error;
		else msg = install ? d.message ?? 'Installed.' : 'Removed.';
		await load();
	}
</script>

<div class="head">
	<h1>Windows &amp; displays</h1>
	<button class="primary" disabled={!dirty} onclick={save}>Save</button>
</div>
<p class="muted">
	Control windows, desktops, screen brightness, power and more from the phone. Add the matching widgets on the phone
	(Desktop, Power &amp; focus, Tools).
</p>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p style="color:var(--ok)">{msg}</p>{/if}

{#if st}
	<section class="card">
		<h2>What works here</h2>
		<p>Desktop: <b>{st.compositor}</b> <span class="muted small">(the phone only offers widgets that work with it)</span></p>
		{#if st.support?.length}
			<table class="support">
				<tbody>
					{#each st.support as s (s.feature)}
						<tr>
							<td><span class="badge" class:off={!s.ok}>{s.ok ? 'Yes' : 'No'}</span></td>
							<td>{s.feature}</td>
							<td class="muted small">{s.ok ? "" : s.note}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		{:else}
			<div class="chips">
				<span class="badge" class:off={!st.abilities.window_list}>App dock</span>
				<span class="badge" class:off={!st.abilities.spaces}>Desktops</span>
				<span class="badge" class:off={!st.abilities.snap}>Snap windows</span>
				<span class="badge" class:off={!st.abilities.layouts}>Saved layouts</span>
				<span class="badge" class:off={!st.abilities.display_setups}>Display setups</span>
			</div>
		{/if}
		<div class="chips">
			<span class="badge" class:off={!st.tools.power_profiles}>Power profiles</span>
		</div>
		{#if st.compositor === 'macOS'}
			<p class="muted small">On a Mac, allow Mira under System Settings → Privacy &amp; Security: <b>Accessibility</b> (to move and close windows) and <b>Screen Recording</b> (for window names and screenshots). Switching desktops isn't possible on a Mac.</p>
		{/if}
		{#if st.gnome_extension}
			<h3>Window control on GNOME</h3>
			<p class="muted small">
				GNOME doesn't let other apps see or move its windows. Mira has a small, optional GNOME extension that does: without it,
				the app dock, snapping, saved layouts, desktops, screens that follow the app in front and the buttons of PC
				notifications on your phone don't work. Nothing is installed unless you click below.
			</p>
			<div class="row wrap">
				{#if st.gnome_extension.live}
					<span class="badge">On</span>
				{:else if st.gnome_extension.installed}
					<span class="badge off">Installed, not loaded yet (log out and back in)</span>
				{/if}
				{#if !st.gnome_extension.installed}
					<button disabled={extBusy} onclick={() => gnomeExtension(true)}>Install the extension</button>
				{:else}
					{#if st.gnome_extension.live && st.gnome_extension.outdated}
						<button disabled={extBusy} onclick={() => gnomeExtension(true)}>Update it (notification buttons)</button>
					{/if}
					{#if !st.gnome_extension.live}<button disabled={extBusy} onclick={() => gnomeExtension(true)}>Switch it on</button>{/if}
					<button class="danger" disabled={extBusy} onclick={() => gnomeExtension(false)}>Remove it</button>
				{/if}
			</div>
		{/if}
		{#if st.compositor_id === 'kde' && !st.abilities.window_list}
			<p class="muted small">KDE didn't answer, so window buttons only act on the window in front.</p>
		{/if}
		{#if !st.tools.rsvg_convert}<p class="muted small">Some app icons are missing from the app dock: install <code>librsvg</code> to show them.</p>{/if}
	</section>

	<section class="card">
		<h2>Brightness</h2>
		{#if st.displays.length}
			{#each st.displays as d (d.target)}
				<p>{d.name} <span class="muted small">({d.target}{d.value != null ? `, ${Math.round(d.value * 100)}%` : ''})</span></p>
			{/each}
			{#each (st.screens ?? []).filter((s) => !s.target) as s (s.connector + s.name)}
				<p class="muted">{s.name} <span class="small">({s.why})</span></p>
			{/each}
		{:else}
			<p class="muted">No display with adjustable brightness found.</p>
		{/if}
		{#if st.compositor === 'macOS'}
			{#if !st.ddc.ddcutil}
				<h3>Other monitors</h3>
				<p class="muted small">The built-in display works as is. For other monitors, install <code>m1ddc</code> (<code>brew install m1ddc</code>), turn on “DDC/CI” in the monitor's own menu if it has it, then press <b>Find displays</b>.</p>
			{/if}
		{:else if !st.ddc.ddcutil || !st.ddc.i2c_dev || !st.ddc.i2c_access}
			<h3>Other monitors</h3>
			<p class="muted small">To change the brightness of plugged-in monitors, set this up once (copy each line into a terminal):</p>
			<ol class="steps">
				<li class:done={st.ddc.ddcutil}>Install the monitor tool: <code>sudo pacman -S ddcutil</code> {#if st.ddc.ddcutil}✓{/if}</li>
				<li class:done={st.ddc.i2c_dev}>
					Turn on monitor control now and at every start:
					<code>sudo modprobe i2c-dev</code> and <code>echo i2c-dev | sudo tee /etc/modules-load.d/i2c-dev.conf</code>
					{#if st.ddc.i2c_dev}✓{/if}
				</li>
				<li class:done={st.ddc.i2c_access}>
					Allow your account to use it: <code>sudo groupadd -f i2c && sudo usermod -aG i2c $USER</code>, then log out and back in.
					{#if st.ddc.i2c_access}✓{:else if st.ddc.in_i2c_group}(done: log out and back in){/if}
				</li>
				<li>Turn on “DDC/CI” in the monitor's own menu if it has it, then press <b>Find displays</b>.</li>
			</ol>
		{/if}
		<button onclick={detect} disabled={detecting}>{detecting ? 'Looking…' : 'Find displays'}</button>
	</section>

	<section class="card">
		<div class="row"><h2 class="grow">Snippets</h2><button onclick={() => { snippets.push({ id: '', name: 'New snippet', text: '' }); touch(); }}>+ Snippet</button></div>
		<p class="muted small">Saved bits of text. On the phone, tap one to copy it on the PC, or hold it to paste it into the app in front.</p>
		{#each snippets as s, i (i)}
			<div class="entry">
				<div class="row">
					<input class="txt sm" bind:value={s.name} oninput={touch} placeholder="Name" />
					<input class="txt xs" bind:value={s.paste_keys} oninput={touch} placeholder="ctrl+v" title="Paste keys (terminals: ctrl+shift+v)" />
					<button title="Delete" onclick={() => { snippets.splice(i, 1); touch(); }}>✕</button>
				</div>
				<textarea class="txt" rows="3" bind:value={s.text} oninput={touch} placeholder="Text"></textarea>
			</div>
		{/each}
	</section>

	<section class="card">
		<div class="row"><h2 class="grow">Focus profiles</h2><button onclick={() => { focus.push({ id: '', name: 'Deep work', dnd: true, close_apps: [], power: '', keep_awake: false }); touch(); }}>+ Profile</button></div>
		<p class="muted small">One toggle tile per profile. On: do not disturb, close distracting apps, hold a power profile. Off: everything goes back.</p>
		{#each focus as f, i (i)}
			<div class="entry">
				<div class="row">
					<input class="txt sm" bind:value={f.name} oninput={touch} placeholder="Name" />
					<label class="inline"><input type="checkbox" bind:checked={f.dnd} onchange={touch} /> Do not disturb</label>
					<label class="inline"><input type="checkbox" bind:checked={f.keep_awake} onchange={touch} /> Keep awake</label>
					<select bind:value={f.power} onchange={touch}>
						<option value="">Power: leave as is</option>
						<option value="performance">Power: performance</option>
						<option value="power-saver">Power: power saver</option>
					</select>
					<button title="Delete" onclick={() => { focus.splice(i, 1); touch(); }}>✕</button>
				</div>
				<input
					class="txt wide"
					value={f.close_apps.join(', ')}
					oninput={(e) => { f.close_apps = e.currentTarget.value.split(',').map((x) => x.trim()).filter(Boolean); touch(); }}
					placeholder="Apps to close when it starts, e.g. discord, steam"
				/>
			</div>
		{/each}
	</section>

	{#if st.abilities.layouts}
		<section class="card">
			<div class="row"><h2 class="grow">Window layouts</h2><button onclick={() => { layouts.push({ id: '', name: 'Side by side', slots: [half('firefox', 0), half('code', 0.5)] }); touch(); }}>+ Layout</button></div>
			<p class="muted small">Puts each app's window in its place with one tap. Positions and sizes are shares of the screen (0 to 1). <b>Capture</b> copies how your windows are arranged right now.</p>
			{#each layouts as l, i (i)}
				<div class="entry">
					<div class="row">
						<input class="txt sm" bind:value={l.name} oninput={touch} placeholder="Name" />
						<button onclick={() => captureLayout(l)}>Capture</button>
						<button onclick={() => { l.slots.push({ app: '', x: 0, y: 0, w: 0.5, h: 1 }); touch(); }}>+ Window</button>
						<button title="Delete" onclick={() => { layouts.splice(i, 1); touch(); }}>✕</button>
					</div>
					{#each l.slots as s, j (j)}
						<div class="row slot">
							<input class="txt sm" bind:value={s.app} oninput={touch} placeholder="app (window class)" />
							<span class="muted small">x</span><input class="txt num" type="number" step="0.05" min="0" max="1" bind:value={s.x} oninput={touch} />
							<span class="muted small">y</span><input class="txt num" type="number" step="0.05" min="0" max="1" bind:value={s.y} oninput={touch} />
							<span class="muted small">w</span><input class="txt num" type="number" step="0.05" min="0" max="1" bind:value={s.w} oninput={touch} />
							<span class="muted small">h</span><input class="txt num" type="number" step="0.05" min="0" max="1" bind:value={s.h} oninput={touch} />
							<input class="txt xs" bind:value={s.space} oninput={touch} placeholder="workspace" />
							<button onclick={() => { l.slots.splice(j, 1); touch(); }}>✕</button>
						</div>
					{/each}
				</div>
			{/each}
		</section>
	{/if}

	{#if st.abilities.display_setups}
		<section class="card">
			<div class="row"><h2 class="grow">Display setups</h2><button onclick={() => { const d = { id: '', name: 'Desk', outputs: [] }; displays.push(d); captureDisplays(displays[displays.length - 1]); }}>+ From current</button></div>
			<p class="muted small">Remembers each screen's resolution, position and size, and puts them back with one tap (until you restart the desktop).</p>
			{#each displays as d, i (i)}
				<div class="entry">
					<div class="row">
						<input class="txt sm" bind:value={d.name} oninput={touch} placeholder="Name" />
						<button onclick={() => captureDisplays(d)}>Capture current</button>
						<button title="Delete" onclick={() => { displays.splice(i, 1); touch(); }}>✕</button>
					</div>
					{#each d.outputs as o, j (j)}
						<div class="row slot">
							<b class="out">{o.output}</b>
							<label class="inline"><input type="checkbox" checked={!o.disabled} onchange={(e) => { o.disabled = !e.currentTarget.checked; touch(); }} /> on</label>
							<input class="txt xs" bind:value={o.mode} oninput={touch} title="Mode, e.g. 2560x1440@144" />
							<input class="txt xs" bind:value={o.position} oninput={touch} title="Position, e.g. 1920x0" />
							<span class="muted small">scale</span><input class="txt num" type="number" step="0.05" bind:value={o.scale} oninput={touch} />
						</div>
					{/each}
				</div>
			{/each}
		</section>
	{/if}

	<section class="card">
		<h2>Presentation remote</h2>
		<p class="muted small">Next and previous slide for the app in front: works with PowerPoint, Google Slides, Keynote and PDF viewers.</p>
		<div class="row wrap">
			<label class="inline">Next <input class="txt xs" bind:value={presenter.next} oninput={touch} /></label>
			<label class="inline">Previous <input class="txt xs" bind:value={presenter.prev} oninput={touch} /></label>
			<label class="inline">Black <input class="txt xs" bind:value={presenter.black} oninput={touch} /></label>
			<label class="inline">Start <input class="txt xs" bind:value={presenter.start} oninput={touch} /></label>
			<label class="inline">End <input class="txt xs" bind:value={presenter.end} oninput={touch} /></label>
		</div>
	</section>

	<section class="card">
		<h2>Clipboard &amp; screenshots</h2>
		<label class="inline"><input type="checkbox" bind:checked={clipboardOn} onchange={touch} /> Clipboard history on the phone (the last 20 things you copied; never saved, and passwords are skipped)</label>
		<label>Screenshots folder <input class="txt" bind:value={shotDir} oninput={touch} placeholder="~/Pictures/Screenshots" /></label>
	</section>
{/if}

<style>
	.head { display: flex; align-items: center; justify-content: space-between; }
	.head h1 { margin: 0; }
	section { margin-bottom: 16px; display: flex; flex-direction: column; gap: 8px; }
	h2 { margin: 0; }
	h3 { margin: 8px 0 0; font-size: 14px; }
	.row { display: flex; align-items: center; gap: 8px; }
	.wrap { flex-wrap: wrap; }
	.grow { flex: 1; }
	.chips { display: flex; flex-wrap: wrap; gap: 6px; }
	.support { border-collapse: collapse; font-size: 13px; }
	.support td { padding: 3px 8px 3px 0; vertical-align: top; }
	.small { font-size: 12px; }
	.entry { border-top: 1px solid var(--line); padding-top: 10px; display: flex; flex-direction: column; gap: 6px; }
	.slot { padding-left: 12px; flex-wrap: wrap; }
	.txt { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	textarea.txt { resize: vertical; }
	.sm { min-width: 180px; }
	.xs { width: 110px; }
	.num { width: 64px; }
	.wide { width: 100%; box-sizing: border-box; }
	.out { min-width: 80px; }
	select { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	label { display: flex; flex-direction: column; gap: 4px; font-size: 13px; color: var(--muted); }
	label.inline { flex-direction: row; align-items: center; gap: 6px; color: var(--text); }
	.steps { margin: 4px 0; padding-left: 20px; display: flex; flex-direction: column; gap: 4px; font-size: 13px; }
	.steps .done { color: var(--muted); }
	code { font-size: 12px; }
</style>
