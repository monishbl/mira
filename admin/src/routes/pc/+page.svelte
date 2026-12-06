<script lang="ts">
	import { onMount } from 'svelte';

	type GpuInfo = {
		name: string; load_pct: number | null; temp_c: number | null; vram_used: number | null;
		vram_total: number | null; power_w: number | null; mhz: number | null;
	};
	type Gpu = { id: string; vendor: string; discrete: boolean; asleep: boolean; info: GpuInfo; fan_rpm: number | null };
	type PowerSource = {
		id: string; name: string; kind: string; pct: number; charging: boolean; plugged: boolean;
		power_w: number | null; minutes: number | null;
	};
	type Reading = { id: string; label: string; group: string; value: number };
	type Screen = { name: string; connector: string; target: string | null; how: string; why: string };
	type Feature = { group: string; name: string; ok: boolean; detail: string };
	type Report = {
		machine: { cpu: string; cores: number; threads: number; memory: number; arch: string; os: string; board: string | null };
		performance: {
			lite: boolean | null; plugins: boolean | null; lite_now: boolean; plugins_now: boolean;
			auto_lite: boolean; plugins_built: boolean; workers: number;
		};
		gpus: Gpu[];
		power: PowerSource[];
		sensors: { temps: Reading[]; fans: Reading[]; cpu_mhz: number | null };
		screens: Screen[];
		audio: { backend: string; jack: string | null; outputs: string[]; inputs: string[] };
		power_profiles: { daemon: string | null; active: string | null; available: string[] | null };
		pi: { under_voltage_now: boolean; throttled_now: boolean; under_voltage_since_boot: boolean; throttled_since_boot: boolean } | null;
		features: Feature[];
	};

	let r = $state<Report | null>(null);
	let err = $state('');
	let msg = $state('');
	let lite = $state<'auto' | 'on' | 'off'>('auto');
	let plugins = $state<'auto' | 'on' | 'off'>('auto');

	const tri = (v: boolean | null): 'auto' | 'on' | 'off' => (v == null ? 'auto' : v ? 'on' : 'off');
	const untri = (v: 'auto' | 'on' | 'off'): boolean | null => (v === 'auto' ? null : v === 'on');

	async function load() {
		try {
			const res = await fetch('/api/hardware');
			r = await res.json();
			if (r) {
				lite = tri(r.performance.lite);
				plugins = tri(r.performance.plugins);
			}
		} catch (e) {
			err = String(e);
		}
	}
	onMount(() => {
		load();
		const t = setInterval(load, 5000);
		return () => clearInterval(t);
	});

	async function savePerf() {
		err = msg = '';
		const res = await fetch('/api/performance', {
			method: 'PUT',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify({ lite: untri(lite), plugins: untri(plugins) })
		});
		const d = await res.json();
		if (d.error) err = d.error;
		else msg = 'Saved. Some changes apply the next time Mira starts.';
		await load();
	}

	const gb = (b: number) => `${(b / 1024 ** 3).toFixed(b < 10 * 1024 ** 3 ? 1 : 0)} GB`;
	const groups = (fs: Feature[]) => [...new Set(fs.map((f) => f.group))];
	const vendor = (v: string) => ({ amd: 'AMD', intel: 'Intel', nvidia: 'NVIDIA', arm: 'ARM' })[v] ?? v;
	const mins = (m: number) => (m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m} min`);
</script>

<div class="head"><h1>This computer</h1></div>
<p class="muted">What Mira found on this computer and what works with it. Widgets that can't work here don't show up on the phone.</p>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p style="color:var(--ok)">{msg}</p>{/if}

{#if r}
	<section class="card">
		<h2>Computer</h2>
		<p><b>{r.machine.cpu || 'CPU'}</b> · {r.machine.cores} cores, {r.machine.threads} threads · {gb(r.machine.memory)} memory</p>
		<p class="muted small">{r.machine.os} on {r.machine.arch}{r.machine.board ? ` · ${r.machine.board}` : ''}</p>
		{#if r.pi && (r.pi.under_voltage_now || r.pi.throttled_now || r.pi.under_voltage_since_boot || r.pi.throttled_since_boot)}
			<p class="error small">
				{#if r.pi.under_voltage_now}The power supply is too weak right now: use a stronger one.{:else if r.pi.under_voltage_since_boot}The power supply was too weak at some point since it started.{/if}
				{#if r.pi.throttled_now} It's running slower to cool down or save power.{:else if r.pi.throttled_since_boot} It slowed down at some point since it started.{/if}
			</p>
		{/if}
	</section>

	<section class="card">
		<h2>Performance</h2>
		<p class="muted small">
			Lite mode makes Mira lighter for small or old computers (like a Raspberry Pi): stats update less often, the music
			visualizer, lyrics and add-ons are off, and phones animate a little less. Automatic turns it on for computers with
			2 GB of memory or less, or 2 processor cores or fewer{r.performance.auto_lite ? ' (like this one)' : ''}.
		</p>
		<div class="row">
			<label class="inline">Lite mode
				<select bind:value={lite}>
					<option value="auto">Automatic</option>
					<option value="on">On</option>
					<option value="off">Off</option>
				</select>
			</label>
			<label class="inline">Add-ons
				<select bind:value={plugins} disabled={!r.performance.plugins_built}>
					<option value="auto">On, except in Lite mode</option>
					<option value="on">On</option>
					<option value="off">Off</option>
				</select>
			</label>
			<button class="primary" onclick={savePerf}>Save</button>
		</div>
		<div class="chips">
			<span class="badge" class:off={!r.performance.lite_now}>Lite mode {r.performance.lite_now ? 'on' : 'off'}</span>
			<span class="badge" class:off={!r.performance.plugins_now}>Add-ons {r.performance.plugins_now ? 'on' : 'off'}</span>
			{#if !r.performance.plugins_built}<span class="badge off">This version has no add-ons</span>{/if}
		</div>
	</section>

	<section class="card">
		<h2>What works</h2>
		{#each groups(r.features) as g (g)}
			<h3>{g}</h3>
			<table>
				<tbody>
					{#each r.features.filter((f) => f.group === g) as f (f.name)}
						<tr>
							<td class="mark" class:ok={f.ok}>{f.ok ? '✓' : '–'}</td>
							<td>{f.name}</td>
							<td class="muted small">{f.ok ? "" : f.detail}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		{/each}
	</section>

	<div class="grid">
		<section class="card">
			<h2>Graphics</h2>
			{#each r.gpus as g (g.id)}
				<p>
					<b>{g.info.name}</b>
					<span class="muted small">{vendor(g.vendor)} · {g.discrete ? 'graphics card' : 'built into the processor'}</span>
				</p>
				{#if g.asleep}
					<p class="muted small">Resting while unused (Mira doesn't wake it up)</p>
				{:else}
					<p class="muted small">
						{[
							g.info.load_pct != null ? `${Math.round(g.info.load_pct)}% busy` : null,
							g.info.temp_c != null ? `${Math.round(g.info.temp_c)}°C` : null,
							g.info.vram_total ? `${gb(g.info.vram_used ?? 0)} of ${gb(g.info.vram_total)}` : null,
							g.info.power_w != null ? `${g.info.power_w.toFixed(1)} W` : null,
							g.info.mhz ? `${Math.round(g.info.mhz)} MHz` : null,
							g.fan_rpm ? `fan ${Math.round(g.fan_rpm)} rpm` : null
						].filter(Boolean).join(' · ') || 'No details available'}
					</p>
				{/if}
			{:else}
				<p class="muted">No GPU found.</p>
			{/each}
		</section>

		<section class="card">
			<h2>Displays</h2>
			{#each r.screens as s (s.connector + s.name)}
				<p>
					{s.name}
					<span class="muted small">
						{s.connector ? s.connector.replace(/^card\d+-/, '') + ' · ' : ''}{s.how === 'backlight' || s.how === 'ddc' ? 'brightness can be changed' : s.why}
					</span>
				</p>
			{:else}
				<p class="muted">No display found.</p>
			{/each}
			<p class="muted small">Plugging a monitor in or out updates this (and the phone's brightness widget) by itself.</p>
		</section>

		<section class="card">
			<h2>Power</h2>
			{#each r.power as p (p.id)}
				<p>
					<b>{p.name}</b> {Math.round(p.pct)}%
					<span class="muted small">
						{p.kind === 'ups' ? 'Backup power · ' : ''}{p.charging ? 'charging' : p.plugged ? 'plugged in' : 'on battery'}{p.power_w ? ` · ${p.power_w.toFixed(1)} W` : ''}{p.minutes ? ` · ${mins(p.minutes)} ${p.charging ? 'to full' : 'left'}` : ''}
					</span>
				</p>
			{:else}
				<p class="muted">No battery (plugged into the wall).</p>
			{/each}
			<p class="muted small">
				Power modes:
				{#if r.power_profiles.daemon || r.machine.os === 'windows'}{r.power_profiles.active ? `now ${r.power_profiles.active}` : 'available'}
				{:else if r.machine.os === 'macos'}not available on a Mac
				{:else}not available (install <code>power-profiles-daemon</code> to switch between saver, balanced and performance){/if}
			</p>
		</section>

		<section class="card">
			<h2>Sound</h2>
			<p>
				<b>{({ pipewire: 'PipeWire', pulseaudio: 'PulseAudio', alsa: 'ALSA (no sound server)', wasapi: 'Windows audio', coreaudio: 'Core Audio', none: 'None' } as Record<string, string>)[r.audio.backend] ?? r.audio.backend}</b>
				
			</p>
			<p class="muted small">Speakers &amp; headphones: {r.audio.outputs.join(', ') || 'none'}</p>
			<p class="muted small">Microphones: {r.audio.inputs.join(', ') || 'none'}</p>
		</section>

		<section class="card">
			<h2>Temperatures &amp; fans</h2>
			{#if r.sensors.temps.length || r.sensors.fans.length}
				{#each r.sensors.temps as t (t.id)}
					<p class="small">{t.label} <span class="muted">{t.group}</span> · {Math.round(t.value)}°C</p>
				{/each}
				{#each r.sensors.fans as f (f.id)}
					<p class="small">{f.label} · {Math.round(f.value)} rpm</p>
				{/each}
			{:else}
				<p class="muted">No temperature or fan sensors.</p>
			{/if}
			{#if r.machine.os === 'windows' && !r.sensors.temps.some((t) => t.id.startsWith('hwinfo:'))}
				<p class="muted small">
					For temperatures and fans on Windows, install the free <b>HWiNFO</b>, open its Settings, turn on
					<b>Shared Memory Support</b> and leave it running (it can start minimized with Windows).
				</p>
			{/if}
		</section>
	</div>
{:else if !err}
	<p class="muted">Looking…</p>
{/if}

<style>
	.head { display: flex; align-items: center; justify-content: space-between; }
	section { margin-bottom: 16px; }
	h3 { margin: 14px 0 6px; font-size: 13px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--muted); }
	table { width: 100%; border-collapse: collapse; }
	td { padding: 4px 6px; border-top: 1px solid var(--line); vertical-align: top; }
	td.mark { width: 22px; color: var(--muted); }
	td.mark.ok { color: var(--ok); font-weight: 700; }
	.small { font-size: 12.5px; }
	.chips { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 10px; }
	.inline { display: inline-flex; align-items: center; gap: 6px; }
	p { margin: 4px 0; }
</style>
