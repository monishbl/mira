<script lang="ts">
	import { api, fmtBytes, type BatteryCfg, type LiveState, type Status, type Stream } from '#lib/api.js';
	import { onMount } from 'svelte';

	let status = $state<Status | null>(null);
	let live = $state<LiveState | null>(null);
	let error = $state('');

	async function refresh() {
		try {
			[status, live] = await Promise.all([api.status(), api.state()]);
			error = '';
		} catch (e) {
			error = `Can't reach Mira on this PC: ${(e as Error).message}`;
		}
	}
	onMount(() => {
		refresh();
		const t = setInterval(refresh, 1000);
		return () => clearInterval(t);
	});

	const pct = (a: number, b: number) => (b ? (a / b) * 100 : 0);
	const ms = (v: number | null) =>
		v == null ? '–' : `${Math.floor(v / 60000)}:${String(Math.floor(v / 1000) % 60).padStart(2, '0')}`;

	// Updates
	type Upd = { version: string; platform: string; url: string | null; default_url: string; auto: boolean; available: { version: string; notes: string } | null; managed: string | null };
	let upd = $state<Upd | null>(null);
	let updUrl = $state('');
	let updMsg = $state('');
	async function loadUpd() {
		upd = await fetch('/api/update').then((r) => r.json()).catch(() => null);
		if (upd?.url && !updUrl) updUrl = upd.url;
	}
	onMount(loadUpd);
	async function updCall(path: string, method = 'POST', body?: unknown) {
		updMsg = '…';
		const r = await fetch(path, { method, headers: body ? { 'content-type': 'application/json' } : {}, body: body ? JSON.stringify(body) : undefined }).then((r) => r.json());
		updMsg = r.error ?? (r.results ? r.results.join(' · ') : r.version ? `Updating to ${r.version}… the page reconnects in a moment.` : 'Checked.');
		loadUpd();
	}

	// Get started: what this PC still needs.
	type Check = { id: string; name: string; ok: boolean; optional: boolean; detail: string; fix: string; page: string };
	let checks = $state<Check[]>([]);
	let showAll = $state(false);
	let copied = $state('');
	const loadChecks = () => fetch('/api/setup').then((r) => r.json()).then((r) => (checks = r.checks ?? [])).catch(() => {});
	onMount(() => {
		loadChecks();
		const t = setInterval(loadChecks, 10000);
		return () => clearInterval(t);
	});
	const todo = $derived(checks.filter((c) => !c.ok && !c.optional));
	const shownChecks = $derived(showAll || todo.length ? checks : []);
	async function copy(c: Check) {
		await navigator.clipboard.writeText(c.fix).catch(() => {});
		copied = c.id;
		setTimeout(() => (copied = ''), 1500);
	}

	// Phone battery notices on this PC.
	let batt = $state<BatteryCfg | null>(null);
	let battLow = $state('');
	let battMsg = $state('');
	onMount(() => {
		fetch('/api/phone-battery').then((r) => r.json()).then((r) => {
			batt = r.config;
			battLow = (r.config.low as number[]).join(', ');
		}).catch(() => {});
	});
	async function saveBatt() {
		if (!batt) return;
		const low = battLow.split(/[,\s]+/).map((s) => parseInt(s, 10)).filter((n) => n > 0 && n <= 100);
		const r = await fetch('/api/phone-battery', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ ...batt, low }) }).then((r) => r.json()).catch((e) => ({ error: e.message }));
		battMsg = r.error ?? 'Saved.';
	}

	async function setVol(s: Stream, v: number) {
		s.volume = v;
		await api.run({ type: 'volume', target: s.id, set: v }).catch((e) => (error = e.message));
	}
	async function toggleMute(s: Stream) {
		await api.run({ type: 'mute', target: s.id }).catch((e) => (error = e.message));
	}
</script>

<h1>Overview</h1>
{#if error}<p class="error">{error}</p>{/if}

{#if shownChecks.length}
	<section class="card" style="margin-bottom:16px">
		<div class="row"><h2>{todo.length ? 'Get started' : 'Setup'}</h2>{#if !todo.length}<button onclick={() => (showAll = false)}>Close</button>{/if}</div>
		{#each shownChecks as c (c.id)}
			<div class="check">
				<div class="row"><b>{c.ok ? '✓' : '○'} {c.name}</b>{#if !c.ok && c.optional}<span class="badge off">optional</span>{/if}</div>
				<p class="muted small">{c.detail}</p>
				{#if c.fix}<pre class="fix">{c.fix}</pre><button onclick={() => copy(c)}>{copied === c.id ? 'Copied' : 'Copy'}</button>{/if}
				{#if !c.ok && c.page}<a href={c.page}>Open</a>{/if}
			</div>
		{/each}
	</section>
{:else if checks.length}
	<p class="muted small">This PC is set up. <button onclick={() => (showAll = true)}>Show the checks</button></p>
{/if}

{#if status && live}
	<div class="grid">
		<section class="card">
			<h2>This computer</h2>
			<div class="kv"><span>Name</span><b>{status.host}</b></div>
			<div class="kv"><span>System</span><b>{({ linux: 'Linux', windows: 'Windows', macos: 'macOS' } as Record<string, string>)[status.os] ?? status.os}</b></div>
			<div class="kv"><span>Mira</span><b>{status.version}</b></div>
			<div class="kv"><span>On for</span><b>{Math.floor(live.stats.uptime_s / 3600)} h</b></div>
		</section>

		<section class="card">
			<h2>Updates</h2>
			{#if upd}
				<div class="kv"><span>Installed</span><b>Mira {upd.version}</b></div>
				{#if upd.available}
					<p><b>Version {upd.available.version} is available.</b> <span class="muted">{upd.available.notes}</span></p>
					<div class="row">
						{#if upd.managed}<p class="muted">{upd.managed}.</p>{:else}<button class="primary" onclick={() => updCall('/api/update/apply')}>Update this PC</button>{/if}
						<button onclick={() => updCall('/api/update/phones')}>Update phones</button>
					</div>
				{:else}
					<p class="muted">Up to date.</p>
				{/if}
				<label class="row" style="margin-top:8px">
					<input type="checkbox" checked={upd.auto} onchange={(e) => updCall('/api/update', 'PUT', { url: upd!.url, auto: e.currentTarget.checked })} />
					<span>Update by itself <span class="muted small">(this PC restarts into the new version; phones get it offered)</span></span>
				</label>
				<details class="adv">
					<summary>Where updates come from</summary>
					<p class="muted small">{upd.url ? 'Your own update file.' : 'Mira\'s releases on GitHub.'}</p>
					<div class="row" style="margin-top:8px">
						<input class="txt" placeholder="Link to an update file (empty: GitHub)" bind:value={updUrl} />
						<button onclick={() => updCall('/api/update', 'PUT', { url: updUrl })}>Save</button>
					</div>
				</details>
				{#if !upd.available}<button style="margin-top:8px" onclick={() => updCall('/api/update/check')}>Check now</button>{/if}
				{#if updMsg}<p class="muted small">{updMsg}</p>{/if}
			{/if}
		</section>

		<section class="card">
			<h2>Phones</h2>
			{#if status.sessions.length === 0}
				<p class="muted">No phone connected. Plug one in with a USB cable, or open Mira on a phone on the same Wi-Fi.</p>
			{/if}
			{#each status.sessions as s, si (s.id)}
				<div class="device">
					<b>{s.name || `Phone${status.sessions.length > 1 ? ` ${si + 1}` : ''}`}</b>
					<div class="row">
						{#each s.paths as p (p.kind)}
							<span class="badge" class:off={!p.active}>
								{({ usb: 'USB cable', tether: 'USB (tethering)', lan: 'Wi-Fi' } as Record<string, string>)[p.kind] ?? p.kind}{p.active ? '' : ' · standby'}
							</span>
						{/each}
						{#if !s.active}<span class="badge off">reconnecting…</span>{/if}
					</div>
				</div>
			{/each}
			{#each status.phone_battery ?? [] as p (p.device)}
				{#if p.level >= 0}
					<div class="kv" class:stale={!p.connected}>
						<span>{p.device} battery{p.connected ? '' : ' (last seen)'}</span>
						<b>{p.level}%{p.charging ? ' ⚡ charging' : ''}</b>
					</div>
					<div class="bar"><span style="width:{p.level}%" class:low={p.level <= 20 && !p.charging}></span></div>
				{/if}
			{/each}
			{#if batt}
				<div class="batt">
					<label class="inline"><input type="checkbox" bind:checked={batt.notify} /> Notify me on this PC about the phone battery</label>
					<div class="battform">
						<label>
							<span class="muted small">Warn below (%)</span>
							<input class="num-in" placeholder="20, 10" bind:value={battLow} disabled={!batt.notify} />
						</label>
						<label>
							<span class="muted small">Say “unplug” at (%)</span>
							<input class="num-in" type="number" min="0" max="100" bind:value={batt.full} disabled={!batt.notify} />
						</label>
						<button onclick={saveBatt}>Save</button>
					</div>
					{#if battMsg}<p class="muted small">{battMsg}</p>{/if}
				</div>
			{/if}
		</section>

		<section class="card">
			<h2>System</h2>
			<div class="kv"><span>CPU</span><b>{live.stats.cpu_pct.toFixed(0)}%{live.stats.cpu_temp_c ? ` · ${live.stats.cpu_temp_c.toFixed(0)} °C` : ''}</b></div>
			<div class="bar"><span style="width:{live.stats.cpu_pct}%"></span></div>
			<div class="cores">
				{#each live.stats.per_core_pct as c, i (i)}<span style="--v:{c}%" title="core {i}: {c.toFixed(0)}%"></span>{/each}
			</div>
			<div class="kv"><span>Memory</span><b>{fmtBytes(live.stats.mem_used)} / {fmtBytes(live.stats.mem_total)}</b></div>
			<div class="bar"><span style="width:{pct(live.stats.mem_used, live.stats.mem_total)}%"></span></div>
			<div class="kv"><span>Network</span><b>↓ {fmtBytes(live.stats.net_rx_bps)}/s · ↑ {fmtBytes(live.stats.net_tx_bps)}/s</b></div>
			{#each live.stats.disks as d (d.mount)}
				<div class="kv"><span>Disk {d.mount}</span><b>{fmtBytes(d.used)} / {fmtBytes(d.total)}</b></div>
				<div class="bar"><span style="width:{pct(d.used, d.total)}%"></span></div>
			{/each}
		</section>

		<section class="card">
			<h2>Now playing</h2>
			{#if live.now_playing}
				{@const np = live.now_playing}
				<div class="np-title">{np.title || 'Unknown title'}</div>
				<div class="muted">{np.artist}{np.album ? ` — ${np.album}` : ''}</div>
				<div class="kv"><span>{np.player}</span><b>{ms(np.position_ms)} / {ms(np.length_ms)}</b></div>
				<div class="row">
					<button onclick={() => api.run({ type: 'media', cmd: 'Previous' })}>⏮</button>
					<button class="primary" onclick={() => api.run({ type: 'media', cmd: 'PlayPause' })}>{np.playing ? '⏸' : '▶'}</button>
					<button onclick={() => api.run({ type: 'media', cmd: 'Next' })}>⏭</button>
				</div>
			{:else}
				<p class="muted">Nothing playing.</p>
			{/if}
		</section>

		<section class="card wide">
			<h2>Volume</h2>
			{#each [['Speakers & headphones', live.audio.outputs], ['Microphones', live.audio.inputs], ['Apps', live.audio.apps]] as [title, list] (title)}
				{#if (list as Stream[]).length}
					<div class="muted sub">{title}</div>
					{#each list as Stream[] as s (s.id)}
						<div class="mix">
							<span class="label" title={s.id}>{s.label}{s.is_default ? ' ★' : ''}</span>
							<input type="range" min="0" max="1" step="0.01" value={s.volume}
								onchange={(e) => setVol(s, +(e.currentTarget as HTMLInputElement).value)} />
							<span class="num">{Math.round(s.volume * 100)}%</span>
							<button class:muted-on={s.mute} onclick={() => toggleMute(s)}>{s.mute ? 'Muted' : 'Mute'}</button>
						</div>
					{/each}
				{/if}
			{/each}
		</section>
	</div>
{/if}

<style>
	.check { padding: 8px 0; border-top: 1px solid var(--hairline); }
	.fix { white-space: pre-wrap; word-break: break-all; font-size: 12px; background: var(--surface-low); padding: 10px; border-radius: 10px; margin: 6px 0; }
	.battform { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 10px; }
	.battform label { display: flex; flex-direction: column; gap: 5px; flex: 1 1 110px; }
	.battform input { width: 100%; max-width: none; }
	.txt { flex: 1; font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	.small { font-size: 12px; }
	.kv { display: flex; justify-content: space-between; gap: 12px; padding: 6px 0; }
	.kv span { color: var(--muted); }
	.device { padding: 8px 0; display: flex; flex-direction: column; gap: 6px; }
	.cores { display: grid; grid-template-columns: repeat(auto-fill, minmax(14px, 1fr)); gap: 3px; margin: 10px 0; }
	.cores span { height: 22px; border-radius: 4px; background: linear-gradient(to top, var(--accent) var(--v), var(--line) var(--v)); }
	.np-title { font-size: 16px; font-weight: 650; }
	.wide { grid-column: 1 / -1; }
	.sub { margin: 10px 0 4px; font-size: 12px; }
	.mix { display: grid; grid-template-columns: minmax(160px, 1.2fr) 3fr 48px 80px; gap: 12px; align-items: center; padding: 4px 0; }
	.label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
	.num { text-align: right; font-variant-numeric: tabular-nums; }
	.muted-on { background: var(--bad); color: white; border-color: var(--bad); }
	.stale { opacity: 0.6; }
	.bar .low { background: var(--bad); }
	.batt { margin-top: 12px; padding-top: 10px; border-top: 1px solid var(--line); display: flex; flex-direction: column; gap: 8px; }
</style>
