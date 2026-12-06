<script lang="ts">
	import { onMount } from 'svelte';

	type TaskDef = { id: string; label: string; runner: string; dir: string; cmd: string };
	type TaskStatus = { state: string; exit: number | null; started: number; last_line: string };
	type Project = { path: string; name: string; exists: boolean; tasks: { task: TaskDef; chosen: boolean; status: TaskStatus }[] };
	type Container = { id: string; name: string; image: string; state: string; status: string };
	type Unit = { unit: string; system: boolean; description: string; active: string; sub: string };
	type ServiceRef = { unit: string; system?: boolean };
	type Overview = {
		projects: Project[];
		docker: { cfg: { socket?: string; only?: string[] } | null; state: { on: boolean; socket: string; error: string; containers: Container[] } };
		services: { cfg: ServiceRef[]; state: { error: string; units: Unit[] } };
		github: { on: boolean; repos: string[] };
		phones: number;
	};

	let ov = $state<Overview | null>(null);
	let msg = $state('');
	let err = $state('');
	let newPath = $state('');
	let filter = $state('');

	async function call<T = { ok: boolean }>(method: string, path: string, body?: unknown): Promise<T> {
		const r = await fetch(path, {
			method,
			headers: body === undefined ? {} : { 'content-type': 'application/json' },
			body: body === undefined ? undefined : JSON.stringify(body)
		});
		const d = await r.json().catch(() => ({}));
		if (!r.ok) throw new Error(d.error ?? `${r.status}`);
		return d as T;
	}
	async function load() {
		ov = await call<Overview>('GET', '/api/dev').catch((e) => {
			err = e.message;
			return ov;
		});
	}
	async function act(f: () => Promise<unknown>, ok?: string) {
		err = msg = '';
		try {
			await f();
			if (ok) msg = ok;
		} catch (e) {
			err = (e as Error).message;
		}
		setTimeout(load, 400);
	}
	onMount(() => {
		load();
		const t = setInterval(load, 3000);
		return () => clearInterval(t);
	});

	// ---- projects -------------------------------------------------------------
	const cfgProjects = () => (ov?.projects ?? []).map((p) => ({ path: p.path, name: p.name, tasks: p.tasks.filter((t) => t.chosen).map((t) => t.task.id) }));
	function choose(p: Project, id: string, on: boolean) {
		const next = cfgProjects().map((x) => (x.name === p.name ? { ...x, tasks: on ? [...x.tasks, id] : x.tasks.filter((t) => t !== id) } : x));
		act(() => call('PUT', '/api/dev/projects', next));
	}
	function removeProject(p: Project) {
		if (!confirm(`Remove ${p.name}? Its tasks leave the phones.`)) return;
		act(() => call('PUT', '/api/dev/projects', cfgProjects().filter((x) => x.name !== p.name)));
	}
	const run = (target: string, op: string) => act(() => call('POST', '/api/dev/run', { target, op }));

	// ---- logs -------------------------------------------------------------------
	let logSource = $state<string | null>(null);
	let logTitle = $state('');
	let logLines = $state<string[]>([]);
	let logBox = $state<HTMLPreElement | null>(null);
	async function fetchLog() {
		if (!logSource) return;
		const r = await call<{ title: string; lines: string[] }>('GET', `/api/dev/logs?source=${encodeURIComponent(logSource)}`).catch((e) => ({ title: logSource!, lines: [e.message] }));
		const atEnd = !logBox || logBox.scrollTop + logBox.clientHeight >= logBox.scrollHeight - 8;
		logTitle = r.title;
		logLines = r.lines;
		if (atEnd) requestAnimationFrame(() => logBox && (logBox.scrollTop = logBox.scrollHeight));
	}
	function openLog(source: string) {
		logSource = source;
		logLines = [];
		fetchLog();
	}
	onMount(() => {
		const t = setInterval(fetchLog, 2000);
		return () => clearInterval(t);
	});

	// ---- docker -------------------------------------------------------------------
	const dockerOnly = $derived(ov?.docker.cfg?.only ?? []);
	function setDocker(cfg: { socket?: string; only?: string[] } | null) {
		act(() => call('PUT', '/api/dev/docker', cfg));
	}
	function toggleOnly(name: string, on: boolean) {
		const all = ov?.docker.state.containers.map((c) => c.name) ?? [];
		// Empty list = all; going from all to a subset lists the rest.
		let only = dockerOnly.length ? [...dockerOnly] : [...all];
		only = on ? [...new Set([...only, name])] : only.filter((n) => n !== name);
		if (only.length === all.length && all.every((n) => only.includes(n))) only = [];
		setDocker({ ...(ov?.docker.cfg ?? {}), only });
	}

	// ---- services -----------------------------------------------------------------
	let unitScope = $state<'user' | 'system'>('user');
	let unitList = $state<Unit[]>([]);
	let unitErr = $state('');
	async function loadUnits() {
		unitErr = '';
		unitList = await call<Unit[]>('GET', `/api/dev/units?system=${unitScope === 'system'}`).catch((e) => {
			unitErr = e.message;
			return [];
		});
	}
	const picked = $derived(new Set((ov?.services.cfg ?? []).map((s) => `${s.system ? 'system' : 'user'}:${s.unit}`)));
	const shownUnits = $derived(unitList.filter((u) => !filter || u.unit.includes(filter) || u.description.toLowerCase().includes(filter.toLowerCase())).slice(0, 60));
	function setServices(list: ServiceRef[]) {
		act(() => call('PUT', '/api/dev/services', list));
	}
	function addUnit(u: Unit) {
		setServices([...(ov?.services.cfg ?? []), { unit: u.unit, system: u.system }]);
	}
	const svcSource = (u: { unit: string; system?: boolean }) => `service:${u.system ? 'system' : 'user'}:${u.unit}`;

	// ---- GitHub ---------------------------------------------------------------------
	let repoText = $state('');
	let myRepos = $state<string[]>([]);
	$effect(() => {
		if (ov && repoText === '' && ov.github.repos.length) repoText = ov.github.repos.join('\n');
	});
	async function loadMyRepos() {
		myRepos = await call<string[]>('GET', '/api/dev/github').catch((e) => {
			err = e.message;
			return [];
		});
	}
	function saveRepos() {
		const repos = repoText.split(/[\n,\s]+/).map((r) => r.trim()).filter(Boolean);
		act(() => call('PUT', '/api/dev/github', repos), 'Repos saved. CI shows on phones as “CI status (repos)”.');
	}

	const stateColor = (s: string) =>
		({ running: 'var(--ok)', active: 'var(--ok)', failed: 'var(--bad)', exited: 'var(--muted)', done: 'var(--accent)', activating: 'var(--warn)' })[s] ?? 'var(--muted)';
</script>

<h1>Dev</h1>
<p class="muted">
	Project tasks, containers and services on the phone: pick what to show here, then add the tiles from the phone's
	gallery (category <b>Dev</b>). Tasks run under Mira in their own process group; stopping one stops everything it started,
	and they stop when Mira exits.
</p>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p style="color:var(--ok)">{msg}</p>{/if}

<section class="card">
	<div class="row"><h2>Project tasks</h2><span class="grow"></span>
		<button onclick={() => act(() => call('POST', '/api/dev/rescan'), 'Rescanned.')}>Rescan</button></div>
	<p class="muted small">Finds <code>package.json</code> scripts, Cargo, Makefile targets and <code>justfile</code> recipes in the folder and the folders right below it.</p>
	<div class="row">
		<input type="text" bind:value={newPath} placeholder="~/Projects/my-app" />
		<button class="primary" disabled={!newPath.trim()} onclick={() => act(async () => { await call('POST', '/api/dev/projects', { path: newPath }); newPath = ''; }, 'Added. Tick the tasks to show on the phones.')}>Add folder</button>
	</div>
	{#each ov?.projects ?? [] as p (p.name)}
		<div class="project">
			<div class="row">
				<b>{p.name}</b><code class="small muted">{p.path}</code>
				{#if !p.exists}<span class="error small">folder missing</span>{/if}
				<span class="grow"></span>
				<button onclick={() => removeProject(p)}>Remove</button>
			</div>
			{#if p.tasks.length === 0}<p class="muted small">No tasks found.</p>{/if}
			<table>
				<tbody>
					{#each p.tasks as t (t.task.id)}
						<tr>
							<td><label class="inline" title="Show on the phones"><input type="checkbox" checked={t.chosen} onchange={(e) => choose(p, t.task.id, (e.currentTarget as HTMLInputElement).checked)} /> phone</label></td>
							<td><b>{t.task.label}</b><div class="small muted mono">{t.task.cmd}</div></td>
							<td><span class="dot" style:background={stateColor(t.status.state)}></span>{t.status.state}{t.status.exit != null && t.status.state === 'failed' ? ` (${t.status.exit})` : ''}</td>
							<td class="mono small muted last">{t.status.last_line}</td>
							<td class="btns">
								{#if t.status.state === 'running'}
									<button onclick={() => run(`task:${t.task.id}`, 'stop')}>Stop</button>
									<button onclick={() => run(`task:${t.task.id}`, 'restart')}>Restart</button>
								{:else}
									<button onclick={() => run(`task:${t.task.id}`, 'start')}>Run</button>
								{/if}
								<button onclick={() => openLog(`task:${t.task.id}`)}>Log</button>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	{/each}
</section>

{#if logSource}
	<section class="card log">
		<div class="row"><h2>Log · {logTitle}</h2><span class="grow"></span><button onclick={() => (logSource = null)}>Close</button></div>
		<pre bind:this={logBox}>{logLines.join('\n') || 'No output yet.'}</pre>
	</section>
{/if}

<section class="card">
	<div class="row"><h2>Containers (Docker / Podman)</h2><span class="grow"></span>
		<span class="badge" class:off={!ov?.docker.cfg}>{ov?.docker.cfg ? (ov.docker.state.error || 'on') : 'off'}</span>
		{#if ov?.docker.cfg}<button onclick={() => setDocker(null)}>Turn off</button>{:else}<button class="primary" onclick={() => setDocker({})}>Turn on</button>{/if}
	</div>
	<p class="muted small">Talks to the engine's socket (<code>/var/run/docker.sock</code>, rootless Docker or <code>podman.socket</code>) and follows its events, so it costs nothing while idle. Your user needs access to the socket.</p>
	{#if ov?.docker.cfg}
		<div class="row">
			<input type="text" placeholder="socket path (empty = find it)" value={ov.docker.cfg.socket ?? ''}
				onchange={(e) => setDocker({ ...ov!.docker.cfg, socket: (e.currentTarget as HTMLInputElement).value.trim() })} />
		</div>
		{#if ov.docker.state.socket}<p class="small muted">Using {ov.docker.state.socket}</p>{/if}
		<table>
			<tbody>
				{#each ov.docker.state.containers as c (c.id)}
					<tr>
						<td><label class="inline"><input type="checkbox" checked={dockerOnly.length === 0 || dockerOnly.includes(c.name)} onchange={(e) => toggleOnly(c.name, (e.currentTarget as HTMLInputElement).checked)} /> phone</label></td>
						<td><b>{c.name}</b><div class="small muted">{c.image}</div></td>
						<td><span class="dot" style:background={stateColor(c.state)}></span>{c.status}</td>
						<td class="btns">
							{#if c.state === 'running'}
								<button onclick={() => run(`docker:${c.name}`, 'stop')}>Stop</button>
								<button onclick={() => run(`docker:${c.name}`, 'restart')}>Restart</button>
							{:else}
								<button onclick={() => run(`docker:${c.name}`, 'start')}>Start</button>
							{/if}
							<button onclick={() => openLog(`docker:${c.name}`)}>Log</button>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{/if}
</section>

<section class="card">
	<div class="row"><h2>systemd services</h2></div>
	<p class="muted small">
		User units (<code>systemctl --user</code>) work without asking. <b>System units</b> go through polkit: starting or stopping
		one may pop up a password prompt on this PC, or be refused if nobody answers it, so prefer user units. Status updates
		live from D-Bus signals.
	</p>
	<table>
		<tbody>
			{#each ov?.services.cfg ?? [] as s, i (svcSource(s))}
				{@const st = ov?.services.state.units.find((u) => u.unit === s.unit && !!u.system === !!s.system)}
				<tr>
					<td><b>{st?.description || s.unit}</b><div class="small muted">{s.unit}{s.system ? ' · system' : ''}</div></td>
					<td><span class="dot" style:background={stateColor(st?.active ?? '')}></span>{st?.active ?? '…'} {st?.sub ? `(${st.sub})` : ''}</td>
					<td class="btns">
						<button onclick={() => run(svcSource(s), 'start')}>Start</button>
						<button onclick={() => run(svcSource(s), 'stop')}>Stop</button>
						<button onclick={() => run(svcSource(s), 'restart')}>Restart</button>
						<button onclick={() => openLog(svcSource(s))}>Log</button>
						<button onclick={() => setServices((ov?.services.cfg ?? []).filter((_, j) => j !== i))}>✕</button>
					</td>
				</tr>
			{/each}
		</tbody>
	</table>
	{#if ov?.services.state.error}<p class="error small">{ov.services.state.error}</p>{/if}
	<div class="row">
		<select bind:value={unitScope} onchange={loadUnits}><option value="user">User units</option><option value="system">System units</option></select>
		<input type="text" bind:value={filter} placeholder="filter" onfocus={() => unitList.length || loadUnits()} />
		<button onclick={loadUnits}>List</button>
	</div>
	{#if unitErr}<p class="error small">{unitErr}</p>{/if}
	{#if unitList.length}
		<div class="units">
			{#each shownUnits as u (u.unit)}
				<div class="row unit">
					<span class="dot" style:background={stateColor(u.active)}></span>
					<span class="grow"><b>{u.unit}</b> <span class="muted small">{u.description}</span></span>
					{#if picked.has(`${u.system ? 'system' : 'user'}:${u.unit}`)}<span class="muted small">added</span>
					{:else}<button onclick={() => addUnit(u)}>Add</button>{/if}
				</div>
			{/each}
		</div>
	{/if}
</section>

<section class="card">
	<div class="row"><h2>GitHub CI</h2><span class="grow"></span>
		<span class="badge" class:off={!ov?.github.on}>{ov?.github.on ? 'on' : 'off'}</span></div>
	<p class="muted small">
		Latest CI result on the default branch of these repos (plus PRs waiting for your review under Integrations → GitHub).
		Uses your <code>gh</code> login. Checked every 3 minutes, only while a phone is connected
		({ov?.phones ?? 0} now). The phone itself never goes online.
	</p>
	<textarea rows="4" bind:value={repoText} placeholder={'owner/repo\nowner/other-repo'}></textarea>
	<div class="row">
		<button class="primary" onclick={saveRepos}>Save repos</button>
		<button onclick={loadMyRepos}>List my repos (gh)</button>
	</div>
	{#if myRepos.length}
		<div class="chips">
			{#each myRepos as r (r)}
				<button class="chip" onclick={() => (repoText = [...new Set([...repoText.split(/\s+/).filter(Boolean), r])].join('\n'))}>+ {r}</button>
			{/each}
		</div>
	{/if}
</section>

<style>
	section { margin-bottom: 16px; display: flex; flex-direction: column; gap: 10px; }
	.grow { flex: 1; }
	.small { font-size: 12px; }
	.mono { font-family: 'JetBrains Mono', ui-monospace, monospace; }
	.project { border-top: 1px solid var(--line); padding-top: 10px; }
	table { width: 100%; border-collapse: collapse; }
	td { padding: 6px 8px; border-bottom: 1px solid var(--line); vertical-align: middle; }
	td.btns { white-space: nowrap; text-align: right; }
	td.last { max-width: 320px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
	.inline { display: flex; align-items: center; gap: 4px; font-size: 12px; }
	.dot { display: inline-block; width: 8px; height: 8px; border-radius: 50%; margin-right: 6px; }
	.log pre { margin: 0; max-height: 420px; overflow: auto; background: var(--surface-low); border: 0; box-shadow: inset 0 0 0 1px var(--line); border-radius: 16px; padding: 10px; font: 12px/1.45 'JetBrains Mono', ui-monospace, monospace; white-space: pre-wrap; }
	.units { max-height: 300px; overflow: auto; box-shadow: inset 0 0 0 1px var(--line); border-radius: 16px; }
	.unit { padding: 4px 10px; border-bottom: 1px solid var(--line); }
	.chips { display: flex; flex-wrap: wrap; gap: 6px; }
	.chip { font-size: 12px; padding: 3px 8px; }
	select { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
</style>
