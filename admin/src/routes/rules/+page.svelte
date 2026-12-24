<script lang="ts">
	import ActionEditor from '#lib/ActionEditor.svelte';
	import { ICONS, api, type Mode, type Action, type CatalogItem, type LiveState } from '#lib/api.js';
	import { beforeNavigate } from '$app/navigation';
	import { onMount } from 'svelte';

	type Trigger = Record<string, unknown> & { type: string };
	type Condition = Record<string, unknown> & { type: string; not?: boolean };
	type Rule = { id: string; name: string; enabled: boolean; trigger: Trigger; conditions?: Condition[]; cooldown_s?: number; actions: Action[] };
	type Run = { at: number; rule: string; name: string; trigger: string; ok: boolean; error: string | null; ms: number; test: boolean };

	let rules = $state<Rule[]>([]);
	let dirty = $state(false);
	let msg = $state('');
	let err = $state('');
	let live = $state<LiveState | null>(null);
	let runs = $state<Run[]>([]);
	let hookUrls = $state<{ local: string; lan: string[] }>({ local: 'http://127.0.0.1:7700/hooks/', lan: [] });
	let catalog = $state<CatalogItem[]>([]);
	let tasks = $state<{ target: string; label: string; kind: string }[]>([]);

	const GROUPS: [string, Record<string, string>][] = [
		['PC', {
			app_focused: 'An app comes to the front',
			app_unfocused: 'An app goes to the back',
			app_launched: 'An app starts',
			app_closed: 'An app quits',
			time: 'At a time of day',
			notification: 'A notification pops up on the PC'
		}],
		['Phone', {
			phone_connected: 'A phone connects',
			phone_disconnected: 'A phone disconnects',
			phone_battery: 'The phone battery reaches a level',
			phone_charging: 'The phone is plugged in / unplugged'
		}],
		['Streaming & calls', {
			obs_recording: 'OBS recording starts/stops',
			obs_streaming: 'OBS stream starts/stops',
			meeting_started: 'A meeting starts',
			meeting_ended: 'A meeting ends',
			calendar: 'A calendar event is about to start or end',
			discord_voice: 'Discord voice joined/left'
		}],
		['Developer', {
			task: 'A project script starts or stops',
			container: 'A container starts or stops',
			ci: 'A GitHub check finishes'
		}],
		['Other', {
			webhook: 'A web link is called (webhook)',
			mqtt: 'A smart-home message arrives (MQTT)',
			home_assistant: 'Something changes in Home Assistant',
			mode: 'A mode is switched on/off',
			signal: 'Another app sends Mira a signal'
		}]
	];
	const DEFAULT_T: Record<string, Trigger> = {
		app_focused: { type: 'app_focused', app: '' },
		app_unfocused: { type: 'app_unfocused', app: '' },
		app_launched: { type: 'app_launched', app: '' },
		app_closed: { type: 'app_closed', app: '' },
		phone_connected: { type: 'phone_connected' },
		phone_disconnected: { type: 'phone_disconnected' },
		phone_battery: { type: 'phone_battery', below: 20 },
		phone_charging: { type: 'phone_charging', on: true },
		time: { type: 'time', at: '09:00', days: [] },
		webhook: { type: 'webhook', name: '', secret: null },
		notification: { type: 'notification', app: '', contains: '' },
		obs_recording: { type: 'obs_recording', on: true },
		obs_streaming: { type: 'obs_streaming', on: true },
		meeting_started: { type: 'meeting_started' },
		meeting_ended: { type: 'meeting_ended' },
		calendar: { type: 'calendar', before: 2, ends: false, contains: '', call: false },
		discord_voice: { type: 'discord_voice', joined: true },
		mqtt: { type: 'mqtt', topic: '', payload: null },
		task: { type: 'task', task: '', state: 'failed' },
		container: { type: 'container', container: '', state: 'exited' },
		ci: { type: 'ci', repo: '', state: 'failure' },
		home_assistant: { type: 'home_assistant', entity: '', to: 'on' },
		mode: { type: 'mode', mode: '', on: true },
		signal: { type: 'signal', name: '' }
	};
	const CONDITIONS: Record<string, [string, Condition]> = {
		time: ['It is between', { type: 'time', from: '09:00', to: '18:00', days: [] }],
		app_focused: ['This app is in front', { type: 'app_focused', app: '' }],
		phone_connected: ['A phone is connected', { type: 'phone_connected' }],
		meeting: ["I'm in a meeting", { type: 'meeting' }],
		obs_recording: ['OBS is recording', { type: 'obs_recording' }],
		obs_streaming: ['OBS is streaming', { type: 'obs_streaming' }],
		mode: ['A mode is on', { type: 'mode', mode: '' }],
		home_assistant: ['In Home Assistant', { type: 'home_assistant', entity: '', is: 'on' }]
	};
	let entities = $state<{ id: string; name: string; state: string }[]>([]);

	// ---- modes ---------------------------------------------------------------------------
	let modes = $state<Mode[]>([]);
	let modesDirty = $state(false);
	const loadModes = async () => {
		modes = ((await api.config()).modes ?? []).map((m) => ({ ...m, on: m.on ?? [], off: m.off ?? [] }));
		modesDirty = false;
	};
	function addMode() {
		modes.push({ id: `mode-${Date.now().toString(36)}`, name: 'Focus', icon: 'do_not_disturb', on: [{ type: 'toast', text: 'Focus on' }], off: [] });
		modesDirty = true;
	}
	async function saveModes() {
		err = msg = '';
		try {
			const { config, rev } = await api.configRev();
			await api.saveConfig({ ...config, modes: $state.snapshot(modes) as Mode[] }, rev);
			msg = 'Modes saved. Add their buttons to the phone from the gallery (Power & focus).';
			modesDirty = false;
		} catch (e) {
			err = (e as Error).message;
		}
	}
	beforeNavigate((n) => {
		if (!dirty && !modesDirty) return;
		if (n.willUnload || !confirm('Leave without saving your changes?')) n.cancel();
	});
	const DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

	async function load() {
		rules = await fetch('/api/rules').then((r) => r.json());
		dirty = false;
	}
	const loadRuns = async () => (runs = await fetch('/api/rules/log').then((r) => r.json()).catch(() => runs));
	onMount(() => {
		load();
		loadModes().catch(() => {});
		loadRuns();
		fetch('/api/integrations/home-assistant').then((r) => r.json()).then((r) => (entities = r.list ?? [])).catch(() => {});
		api.state().then((s) => (live = s));
		api.catalog().then((c) => (catalog = c.filter((i) => i.tile.on_press))).catch(() => {});
		fetch('/api/rules/hook-urls').then((r) => r.json()).then((u) => (hookUrls = u)).catch(() => {});
		fetch('/api/dev/targets').then((r) => r.json()).then((t) => (tasks = t)).catch(() => {});
		const t = setInterval(loadRuns, 4000);
		return () => clearInterval(t);
	});
	const targets = $derived(
		live ? [...live.audio.outputs, ...live.audio.inputs, ...live.audio.apps].map((s) => ({ id: s.id, label: s.label })) : []
	);
	const lastRun = (id: string) => runs.find((r) => r.rule === id);

	async function save() {
		err = msg = '';
		const clean = $state.snapshot(rules).map((r) => {
			const t = { ...r.trigger } as Record<string, unknown>;
			for (const k of ['app', 'contains']) if (t[k] === '') delete t[k];
			if (t.type === 'webhook' && !t.secret) delete t.secret;
			for (const k of ['above', 'below']) if (t.type === 'home_assistant' && (t[k] === '' || t[k] == null)) delete t[k];
			return { ...r, trigger: t };
		});
		const d = await fetch('/api/rules', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(clean) })
			.then((r) => r.text())
			.then((t) => {
				try {
					return JSON.parse(t);
				} catch {
					// Not JSON: the daemon couldn't read a rule.
					const f = /missing field `(\w+)`/.exec(t)?.[1];
					return { error: f ? `Not saved: a rule still needs its “${f}”.` : `Not saved: ${t}` };
				}
			})
			.catch(() => ({ error: "Mira isn't running on this PC." }));
		if (d.error) err = d.error;
		else {
			msg = 'Saved. Your automations are on.';
			dirty = false;
		}
	}
	async function test(r: Rule) {
		err = msg = '';
		const run: Run = await fetch('/api/rules/test', {
			method: 'POST',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify($state.snapshot(r))
		}).then((x) => x.json());
		if (run.ok) msg = `Ran “${r.name}” (${run.ms} ms).`;
		else err = `“${r.name}”: ${run.error ?? 'failed'}`;
		loadRuns();
	}
	function add() {
		rules.push({ id: `rule-${Date.now().toString(36)}`, name: 'New rule', enabled: true, trigger: structuredClone(DEFAULT_T.app_focused), actions: [{ type: 'toast', text: 'Hello' }] });
		dirty = true;
	}
	function newSecret(r: Rule) {
		const b = crypto.getRandomValues(new Uint8Array(16));
		r.trigger.secret = [...b].map((x) => x.toString(16).padStart(2, '0')).join('');
		dirty = true;
	}
	function addFromCatalog(r: Rule, id: string) {
		const item = catalog.find((c) => c.id === id);
		if (item?.tile.on_press) {
			r.actions.push(structuredClone($state.snapshot(item.tile.on_press) as Action));
			dirty = true;
		}
	}
	const fmtTime = (s: number) => new Date(s * 1000).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit' });
	const curl = (r: Rule, base: string) =>
		`curl -X POST ${base}${r.trigger.name || 'name'}${r.trigger.secret ? ` -H 'X-Mira-Secret: ${r.trigger.secret}'` : ''} -d 'hello'`;
</script>

<div class="head">
	<h1>Automations</h1>
	<div class="row">
		<button onclick={add}>+ New automation</button>
		<button class="primary" disabled={!dirty} onclick={save}>Save</button>
	</div>
</div>
<p class="muted">
	When something happens, Mira does something for you: for example, show the music screen on the phone when Spotify
	opens, or mute the mic when a meeting starts.
</p>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p style="color:var(--ok)">{msg}</p>{/if}
{#if rules.length === 0}<p class="muted">No automations yet.</p>{/if}

{#each rules as r, ri (r.id)}
	{@const last = lastRun(r.id)}
	<section class="card rule" class:off={!r.enabled} oninput={() => (dirty = true)} onchange={() => (dirty = true)}>
		<div class="row">
			<input class="name" bind:value={r.name} />
			<label class="inline"><input type="checkbox" bind:checked={r.enabled} /> On</label>
			<button onclick={() => test(r)} title="Run the actions now">▶ Test</button>
			<button onclick={() => { if (confirm(`Delete “${r.name}”?`)) { rules.splice(ri, 1); dirty = true; } }}>Delete</button>
		</div>
		{#if last}
			<div class="small" class:error={!last.ok} class:muted={last.ok}>
				Last run {fmtTime(last.at)}{last.test ? ' (test)' : ` · ${last.trigger}`} · {last.ok ? `ok, ${last.ms} ms` : last.error}
			</div>
		{/if}
		<div class="row when">
			<b>When</b>
			<select value={r.trigger.type} onchange={(e) => (r.trigger = structuredClone(DEFAULT_T[(e.currentTarget as HTMLSelectElement).value]))}>
				{#each GROUPS as [g, items] (g)}
					<optgroup label={g}>
						{#each Object.entries(items) as [k, v] (k)}<option value={k}>{v}</option>{/each}
					</optgroup>
				{/each}
			</select>
			{#if ['app_focused', 'app_unfocused', 'app_launched', 'app_closed'].includes(r.trigger.type)}
				<input type="text" placeholder="app, e.g. obs, code, firefox" bind:value={r.trigger.app} />
				{#if live?.focus}<button onclick={() => { r.trigger.app = live!.focus!.app; dirty = true; }}>Use “{live.focus.app}”</button>{/if}
			{:else if r.trigger.type === 'time'}
				<input type="time" bind:value={r.trigger.at} />
				{#each DAYS as d, i (d)}
					<label class="inline day"><input type="checkbox" checked={(r.trigger.days as number[]).includes(i + 1)}
						onchange={(e) => { const s = new Set(r.trigger.days as number[]); (e.currentTarget as HTMLInputElement).checked ? s.add(i + 1) : s.delete(i + 1); r.trigger.days = [...s].sort(); dirty = true; }} />{d}</label>
				{/each}
				<span class="muted small">(none = every day)</span>
			{:else if r.trigger.type === 'webhook'}
				<input type="text" placeholder="name" bind:value={r.trigger.name} />
				<input type="text" placeholder="password (needed from other devices)" value={(r.trigger.secret as string) ?? ''}
					oninput={(e) => { const v = (e.currentTarget as HTMLInputElement).value.trim(); r.trigger.secret = v || null; dirty = true; }} />
				<button onclick={() => newSecret(r)}>Generate</button>
			{:else if r.trigger.type === 'notification'}
				<input type="text" placeholder="from app (optional)" bind:value={r.trigger.app} />
				<input type="text" placeholder="containing (optional)" bind:value={r.trigger.contains} />
			{:else if r.trigger.type === 'mqtt'}
				<input type="text" placeholder="topic (+ and # allowed)" bind:value={r.trigger.topic} />
				<input type="text" placeholder="only when the message is (optional)" value={(r.trigger.payload as string) ?? ''}
					oninput={(e) => { const v = (e.currentTarget as HTMLInputElement).value; r.trigger.payload = v === '' ? null : v; dirty = true; }} />
			{:else if r.trigger.type === 'obs_recording' || r.trigger.type === 'obs_streaming'}
				<select bind:value={r.trigger.on}><option value={true}>starts</option><option value={false}>stops</option></select>
			{:else if r.trigger.type === 'phone_battery'}
				<select value={r.trigger.above != null ? 'above' : 'below'}
					onchange={(e) => { const lvl = (r.trigger.below ?? r.trigger.above ?? 20) as number; r.trigger = (e.currentTarget as HTMLSelectElement).value === 'above' ? { type: 'phone_battery', above: lvl } : { type: 'phone_battery', below: lvl }; dirty = true; }}>
					<option value="below">falls to (unplugged)</option><option value="above">charges up to</option>
				</select>
				<input type="number" min="1" max="100" value={(r.trigger.below ?? r.trigger.above ?? 20) as number}
					oninput={(e) => { const v = Math.max(1, Math.min(100, Number((e.currentTarget as HTMLInputElement).value) || 0)); if (r.trigger.above != null) r.trigger.above = v; else r.trigger.below = v; dirty = true; }} /> %
			{:else if r.trigger.type === 'calendar'}
				<input class="secs" type="number" min="0" max="1440" value={(r.trigger.before ?? 0) as number}
					oninput={(e) => { r.trigger.before = Math.max(0, Math.min(1440, Math.floor(Number((e.currentTarget as HTMLInputElement).value) || 0))); dirty = true; }} /> minutes before it
				<select bind:value={r.trigger.ends}><option value={false}>starts</option><option value={true}>ends</option></select>
				<input type="text" placeholder="title contains (optional)" bind:value={r.trigger.contains} />
				<label class="inline"><input type="checkbox" bind:checked={r.trigger.call as boolean} /> only with a call link</label>
			{:else if r.trigger.type === 'phone_charging'}
				<select bind:value={r.trigger.on}><option value={true}>plugged in</option><option value={false}>unplugged</option></select>
			{:else if r.trigger.type === 'discord_voice'}
				<select bind:value={r.trigger.joined}><option value={true}>joined</option><option value={false}>left</option></select>
			{:else if r.trigger.type === 'task'}
				<select bind:value={r.trigger.task}>
					<option value="">Choose a task…</option>
					{#each tasks.filter((t) => t.kind === 'Task') as t (t.target)}<option value={t.target.slice(5)}>{t.label}</option>{/each}
				</select>
				<select bind:value={r.trigger.state}>
					<option value="">changes</option><option value="running">starts</option><option value="done">succeeds</option>
					<option value="failed">fails</option><option value="stopped">is stopped</option>
				</select>
			{:else if r.trigger.type === 'container'}
				<input type="text" placeholder="container name (empty = any)" bind:value={r.trigger.container} />
				<select bind:value={r.trigger.state}><option value="">starts or stops</option><option value="running">starts</option><option value="exited">stops</option></select>
			{:else if r.trigger.type === 'ci'}
				<input type="text" placeholder="owner/repo (empty = any watched)" bind:value={r.trigger.repo} />
				<select bind:value={r.trigger.state}><option value="">finishes</option><option value="success">passes</option><option value="failure">fails</option></select>
			{:else if r.trigger.type === 'home_assistant'}
				<input type="text" list="ha-entities" placeholder="entity, e.g. binary_sensor.door" bind:value={r.trigger.entity} />
				<select value={r.trigger.above != null ? 'above' : r.trigger.below != null ? 'below' : 'to'}
					onchange={(e) => { const v = (e.currentTarget as HTMLSelectElement).value; const entity = r.trigger.entity; r.trigger = v === 'to' ? { type: 'home_assistant', entity, to: 'on' } : { type: 'home_assistant', entity, to: '', [v]: 25 }; dirty = true; }}>
					<option value="to">becomes (empty = any change)</option><option value="above">rises above</option><option value="below">falls below</option>
				</select>
				{#if r.trigger.above != null}<input type="number" step="any" bind:value={r.trigger.above} />
				{:else if r.trigger.below != null}<input type="number" step="any" bind:value={r.trigger.below} />
				{:else}<input type="text" placeholder="on" bind:value={r.trigger.to} />{/if}
			{:else if r.trigger.type === 'mode'}
				<select bind:value={r.trigger.mode}><option value="">any mode</option>{#each modes as m (m.id)}<option value={m.id}>{m.name}</option>{/each}</select>
				<select bind:value={r.trigger.on}><option value={true}>is switched on</option><option value={false}>is switched off</option></select>
			{:else if r.trigger.type === 'signal'}
				<input type="text" placeholder="e.g. meeting:started" bind:value={r.trigger.name} />
			{/if}
		</div>
		{#if r.trigger.type === 'webhook'}
			<div class="hook small">
				<div class="muted">To run it, open this link from another program or script:</div>
				<div><span class="muted">On this PC:</span> <code>{curl(r, hookUrls.local)}</code></div>
				{#each hookUrls.lan as u (u)}
					<div><span class="muted">From other devices at home:</span> <code>{curl(r, u)}</code>{#if !r.trigger.secret}<span class="error"> set a password first</span>{:else if String(r.trigger.secret).length < 16}<span class="error"> use a password of 16+ characters (Generate)</span>{/if}</div>
				{/each}
			</div>
		{:else if ['meeting_started', 'meeting_ended', 'discord_voice', 'signal'].includes(r.trigger.type)}
			<p class="muted small">Needs Meetings or Discord set up under Apps &amp; services.</p>
		{:else if r.trigger.type === 'calendar'}
			<p class="muted small">Uses the calendars under Apps &amp; services. All-day events don't count. In a message, {'{{payload}}'} is the event's title.</p>
		{:else if r.trigger.type === 'app_launched' || r.trigger.type === 'app_closed'}
			<p class="muted small">Type the app's name as your system knows it, e.g. firefox. Mira checks every 3 seconds.</p>
		{:else if r.trigger.type === 'ci'}
			<p class="muted small">Pick the repositories under <a href="/dev">Developer tools</a>.</p>
		{/if}
		<div class="row when">
			<b>Only if</b>
			<select value="" onchange={(e) => { const v = (e.currentTarget as HTMLSelectElement).value; if (v) r.conditions = [...(r.conditions ?? []), structuredClone(CONDITIONS[v][1])]; (e.currentTarget as HTMLSelectElement).value = ''; dirty = true; }}>
				<option value="">+ Add a condition…</option>
				{#each Object.entries(CONDITIONS) as [k, [l]] (k)}<option value={k}>{l}</option>{/each}
			</select>
			<span class="muted small">Run at most once every</span>
			<input class="secs" type="number" min="0" value={r.cooldown_s ?? 0} oninput={(e) => { r.cooldown_s = Math.max(0, Math.floor(Number(e.currentTarget.value) || 0)); dirty = true; }} />
			<span class="muted small">seconds (0 = every time)</span>
		</div>
		{#each r.conditions ?? [] as c, ci (ci)}
			<div class="row when">
				<select value={c.not ? 'not' : 'is'} onchange={(e) => { c.not = (e.currentTarget as HTMLSelectElement).value === 'not'; dirty = true; }}><option value="is">if</option><option value="not">if not</option></select>
				<span>{CONDITIONS[c.type]?.[0] ?? c.type}</span>
				{#if c.type === 'time'}
					<input type="time" bind:value={c.from} /> and <input type="time" bind:value={c.to} />
					{#each DAYS as d, i (d)}
						<label class="inline day"><input type="checkbox" checked={((c.days as number[]) ?? []).includes(i + 1)}
							onchange={(e) => { const s = new Set((c.days as number[]) ?? []); e.currentTarget.checked ? s.add(i + 1) : s.delete(i + 1); c.days = [...s].sort(); dirty = true; }} />{d}</label>
					{/each}
				{:else if c.type === 'app_focused'}
					<input type="text" placeholder="app, e.g. obs" bind:value={c.app} />
				{:else if c.type === 'mode'}
					<select bind:value={c.mode}><option value="">any mode</option>{#each modes as m (m.id)}<option value={m.id}>{m.name}</option>{/each}</select>
				{:else if c.type === 'home_assistant'}
					<input type="text" list="ha-entities" placeholder="entity, e.g. person.me" bind:value={c.entity} /> is <input type="text" placeholder="home" bind:value={c.is} />
				{/if}
				<button onclick={() => { r.conditions!.splice(ci, 1); dirty = true; }}>Remove</button>
			</div>
		{/each}
		<b>Then</b>
		<div class="actions">
			{#each r.actions as _, ai (ai)}
				<ActionEditor bind:action={r.actions[ai]} {targets} onremove={() => { r.actions.splice(ai, 1); dirty = true; }} />
			{/each}
			<div class="row">
				<button onclick={() => { r.actions.push({ type: 'toast', text: '' }); dirty = true; }}>+ Add action</button>
				<button onclick={() => { r.actions.push({ type: 'http', method: 'POST', url: '', headers: { 'Content-Type': 'application/json' }, body: '{"rule":"{{rule}}","trigger":"{{trigger}}"}' }); dirty = true; }}>+ Call a web link</button>
				{#if catalog.length}
					<select value="" onchange={(e) => { addFromCatalog(r, (e.currentTarget as HTMLSelectElement).value); (e.currentTarget as HTMLSelectElement).value = ''; }}>
						<option value="">+ Same as a phone button…</option>
						{#each catalog as c (c.id)}<option value={c.id}>{c.category}: {c.name}</option>{/each}
					</select>
				{/if}
			</div>
		</div>
	</section>
{/each}

<datalist id="ha-entities">{#each entities as e (e.id)}<option value={e.id}>{e.name} ({e.state})</option>{/each}</datalist>

<div class="head">
	<h2>Modes</h2>
	<div class="row">
		<button onclick={addMode}>+ New mode</button>
		<button class="primary" disabled={!modesDirty} onclick={saveModes}>Save modes</button>
	</div>
</div>
<p class="muted">Several things switched with one tap: Focus, Streaming, Movie. One mode is on at a time; switching to another runs the first one's “off” steps.</p>
{#each modes as m, mi (m.id)}
	<section class="card rule" oninput={() => (modesDirty = true)} onchange={() => (modesDirty = true)}>
		<div class="row">
			<input class="name" bind:value={m.name} />
			<select bind:value={m.icon}>{#each ICONS as i (i)}<option value={i}>{i}</option>{/each}</select>
			<button onclick={() => { if (confirm(`Delete “${m.name}”?`)) { modes.splice(mi, 1); modesDirty = true; } }}>Delete</button>
		</div>
		{#each [['on', 'When switched on'], ['off', 'When switched off']] as [k, title] (k)}
			{@const list = m[k as 'on' | 'off']}
			<b>{title}</b>
			<div class="actions">
				{#each list as _, ai (ai)}
					<ActionEditor bind:action={list[ai]} {targets} onremove={() => { list.splice(ai, 1); modesDirty = true; }} />
				{/each}
				<div class="row"><button onclick={() => { list.push({ type: 'toast', text: '' }); modesDirty = true; }}>+ Add action</button></div>
			</div>
		{/each}
	</section>
{/each}

<section class="card">
	<div class="row"><h2>Recent runs</h2><span class="grow"></span><button onclick={loadRuns}>Refresh</button></div>
	{#if runs.length === 0}<p class="muted">Nothing has run yet.</p>{/if}
	<table>
		<tbody>
			{#each runs.slice(0, 30) as x, i (i)}
				<tr>
					<td class="small muted">{fmtTime(x.at)}</td>
					<td><b>{x.name}</b></td>
					<td class="small">{x.test ? 'test' : x.trigger}</td>
					<td class="small" class:error={!x.ok} style:color={x.ok ? 'var(--ok)' : undefined}>{x.ok ? `ok · ${x.ms} ms` : x.error}</td>
				</tr>
			{/each}
		</tbody>
	</table>
</section>

<style>
	.head { display: flex; align-items: center; justify-content: space-between; }
	.head h1 { margin: 0; }
	.row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
	.grow { flex: 1; }
	.rule { display: flex; flex-direction: column; gap: 10px; margin-bottom: 14px; }
	.rule.off { opacity: 0.6; }
	.name { font: 600 16px 'Inter', sans-serif; flex: 1; border: 0; box-shadow: none; background: transparent; color: var(--text); padding: 4px 6px; border-radius: 8px; }
	.name:hover, .name:focus { box-shadow: inset 0 0 0 1px var(--line); }
	.inline { display: flex; align-items: center; gap: 4px; font-size: 13px; }
	.day { font-size: 12px; }
	.when select, .when input[type='text'], .when input[type='time'], .actions select { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	.when input[type='text'] { width: auto; flex: 1; min-width: 180px; }
	.actions { display: flex; flex-direction: column; gap: 8px; }
	.small { font-size: 12px; }
	.secs { width: 80px; }
	.hook { display: flex; flex-direction: column; gap: 4px; }
	.hook code { word-break: break-all; }
	table { width: 100%; border-collapse: collapse; }
	td { padding: 5px 8px; border-bottom: 1px solid var(--line); }
</style>
