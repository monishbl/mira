<script lang="ts">
	import { api, fmtBytes, type LiveState, type Status, type Stream } from '#lib/api.js';
	import { onMount } from 'svelte';

	let status = $state<Status | null>(null);
	let live = $state<LiveState | null>(null);
	let error = $state('');

	async function refresh() {
		try {
			[status, live] = await Promise.all([api.status(), api.state()]);
			error = '';
		} catch (e) {
			error = `Can't reach mirad: ${(e as Error).message}`;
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

{#if status && live}
	<div class="grid">
		<section class="card">
			<h2>This PC</h2>
			<div class="kv"><span>Host</span><b>{status.host}</b></div>
			<div class="kv"><span>OS</span><b>{status.os}</b></div>
			<div class="kv"><span>Daemon</span><b>mirad {status.version}</b></div>
			<div class="kv"><span>Uptime</span><b>{Math.floor(live.stats.uptime_s / 3600)} h</b></div>
			<div class="row" style="margin-top:10px;flex-wrap:wrap">
				{#each Object.entries(status.features) as [k, on] (k)}
					<span class="badge" class:off={!on}>{k}</span>
				{/each}
			</div>
		</section>

		<section class="card">
			<h2>Devices</h2>
			{#if status.sessions.length === 0}
				<p class="muted">No phone connected. Plug one in over USB, or enable Wi-Fi with <code>--lan</code>.</p>
			{/if}
			{#each status.sessions as s (s.id)}
				<div class="device">
					<b>Session {s.id}</b>
					<div class="row">
						{#each s.paths as p (p.kind)}
							<span class="badge" class:off={!p.active}>
								{p.kind.toUpperCase()}{p.rtt_ms != null ? ` · ${p.rtt_ms.toFixed(1)} ms` : ''}
							</span>
						{/each}
						{#if !s.active}<span class="badge off">reconnecting…</span>{/if}
					</div>
				</div>
			{/each}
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
			<h2>Mixer</h2>
			{#each [['Outputs', live.audio.outputs], ['Inputs', live.audio.inputs], ['Apps', live.audio.apps]] as [title, list] (title)}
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
</style>
