<script lang="ts">
	import { onMount } from 'svelte';

	type Transfer = {
		id: number; outgoing: boolean; name: string; size: number; mime: string; done: number;
		status: 'queued' | 'waiting' | 'asking' | 'active' | 'done' | 'failed' | 'cancelled';
		note: string; path: string; text?: string; at: number; rate: number;
	};
	type Device = { key: string; name: string; connected: boolean; ready: boolean; max: number; transfers: Transfer[] };
	type Settings = { folder?: string; ask: boolean; clipboard: boolean; max_mb: number; clipboard_to_phone?: boolean };
	type Info = { folder: string; default_folder: string; settings: Settings; devices: Device[] };
	type Upload = { name: string; loaded: number; total: number };

	let info = $state<Info | null>(null);
	let err = $state('');
	let msg = $state('');
	let device = $state('');
	let dropping = $state(false);
	let uploads = $state<Upload[]>([]);
	let text = $state('');
	let folder = $state('');

	async function call(method: string, path: string, body?: unknown) {
		const r = await fetch(path, {
			method,
			headers: body ? { 'content-type': 'application/json' } : {},
			body: body ? JSON.stringify(body) : undefined
		});
		const d = await r.json().catch(() => ({}));
		if (!r.ok || d.error) throw new Error(d.error ?? r.statusText);
		return d;
	}

	const load = async () => {
		try {
			const i: Info = await call('GET', '/api/files');
			if (!info) folder = i.settings.folder ?? '';
			info = i;
			// The connected phone by default; keep the user's pick while it's paired.
			if (!i.devices.some((d) => d.key === device)) device = (i.devices.find((d) => d.connected) ?? i.devices[0])?.key ?? '';
		} catch (e) {
			err = (e as Error).message;
		}
	};
	onMount(() => {
		load();
		const t = setInterval(load, 1000);
		return () => clearInterval(t);
	});

	const chosen = $derived(info?.devices.find((d) => d.key === device));
	const all = $derived(
		(info?.devices ?? [])
			.flatMap((d) => d.transfers.map((t) => ({ ...t, device: d.name })))
			.sort((a, b) => Number(b.status !== 'done' && b.status !== 'failed' && b.status !== 'cancelled') - Number(a.status !== 'done' && a.status !== 'failed' && a.status !== 'cancelled') || b.at - a.at)
	);
	const finished = (t: Transfer) => t.status === 'done' || t.status === 'failed' || t.status === 'cancelled';

	const size = (n: number) =>
		n >= 1 << 30 ? `${(n / (1 << 30)).toFixed(1)} GB` : n >= 1 << 20 ? `${(n / (1 << 20)).toFixed(1)} MB` : n >= 1024 ? `${Math.round(n / 1024)} KB` : `${n} B`;
	const pct = (t: Transfer) => (t.size ? Math.floor((t.done / t.size) * 100) : 100);

	function line(t: Transfer & { device: string }) {
		if (t.text !== undefined) return t.outgoing ? `To ${t.device}` : `From ${t.device}${info?.settings.clipboard ? ' · copied' : ''}`;
		switch (t.status) {
			case 'queued': return `Queued for ${t.device} · ${size(t.size)}`;
			case 'waiting': return t.note || `Waiting for ${t.device}`;
			case 'asking': return `${t.device} wants to send this (${size(t.size)})`;
			case 'active': return `${pct(t)}% of ${size(t.size)}${t.rate ? ` · ${size(t.rate)}/s` : ''}`;
			case 'done': return t.outgoing ? `Sent to ${t.device} · ${size(t.size)}` : `From ${t.device} · ${size(t.size)}`;
			default: return t.note || (t.status === 'cancelled' ? 'Cancelled' : 'Failed');
		}
	}

	const act = (id: number, action: string) => call('POST', `/api/files/${id}/${action}`).then(load).catch((e) => (err = e.message));

	/** One upload (with progress); the PC queues it for the phone. */
	function upload(f: File, i: number): Promise<void> {
		return new Promise((done) => {
			const x = new XMLHttpRequest();
			x.open('POST', `/api/files/upload?name=${encodeURIComponent(f.name)}&device=${encodeURIComponent(device)}`);
			x.setRequestHeader('content-type', 'application/octet-stream');
			x.upload.onprogress = (e) => (uploads[i] = { ...uploads[i], loaded: e.loaded });
			x.onload = () => {
				if (x.status !== 200) {
					try {
						err = `${f.name}: ${JSON.parse(x.responseText).error}`;
					} catch {
						err = `${f.name}: ${x.status}`;
					}
				}
				done();
			};
			x.onerror = () => {
				err = `${f.name}: the upload failed`;
				done();
			};
			x.send(f);
		});
	}

	async function send(files: File[]) {
		if (!files.length) return;
		err = msg = '';
		if (!device) {
			err = 'No paired phone yet: pair one on the Devices page.';
			return;
		}
		uploads = files.map((f) => ({ name: f.name, loaded: 0, total: f.size }));
		for (const [i, f] of files.entries()) await upload(f, i);
		uploads = [];
		load();
	}

	function pick(e: Event) {
		const input = e.currentTarget as HTMLInputElement;
		send(Array.from(input.files ?? []));
		input.value = '';
	}

	function drop(e: DragEvent) {
		dropping = false;
		if (!e.dataTransfer?.files.length) return;
		e.preventDefault();
		send(Array.from(e.dataTransfer.files));
	}

	async function sendText() {
		if (!text.trim()) return;
		try {
			await call('POST', '/api/files/text', { text, device });
			text = '';
			load();
		} catch (e) {
			err = (e as Error).message;
		}
	}

	async function save(s: Partial<Settings>) {
		err = msg = '';
		try {
			await call('PUT', '/api/files/settings', s);
			msg = 'Saved.';
			load();
		} catch (e) {
			err = (e as Error).message;
		}
	}
	const sizes = [100, 500, 1024, 2048, 4096, 8192, 16384, 65536];
</script>

<h1>Files</h1>
{#if err}<p class="error">{err}</p>{/if}

{#if info}
	<div class="grid">
		<section class="card">
			<h2>Send to a phone</h2>
			{#if info.devices.length === 0}
				<p class="muted">No paired phone yet: pair one on the <a href="/devices">Devices</a> page.</p>
			{:else}
				<label class="row pickdev">
					To
					<select bind:value={device}>
						{#each info.devices as d (d.key)}
							<option value={d.key}>{d.name}{d.connected ? (d.ready ? '' : ' (update the app)') : ' (offline: queued)'}</option>
						{/each}
					</select>
				</label>
				<!-- svelte-ignore a11y_no_static_element_interactions -->
				<div
					class="drop"
					class:on={dropping}
					ondragover={(e) => {
						e.preventDefault();
						dropping = true;
					}}
					ondragleave={() => (dropping = false)}
					ondrop={drop}
				>
					<p>Drop photos, videos or any files here</p>
					<label class="button">Choose files…<input type="file" multiple onchange={pick} hidden /></label>
				</div>
				{#if uploads.length}
					{#each uploads as u (u.name)}
						<div class="muted small">{u.name}: handing to Mira… {u.total ? Math.floor((u.loaded / u.total) * 100) : 100}%</div>
						<div class="bar"><span style:width="{u.total ? (u.loaded / u.total) * 100 : 100}%"></span></div>
					{/each}
				{/if}
				<p class="muted small">
					{#if chosen && !chosen.connected}{chosen.name} isn't connected: files wait here and go when it's back.
					{:else if chosen && !chosen.ready}{chosen.name} has an older Mira app: update it to receive files.
					{:else}Photos and videos land in the phone's gallery (Pictures/Mira, Movies/Mira), other files in Download/Mira.{/if}
					You can also use <b>Send a file to phone…</b> in Mira's tray menu.
				</p>
				<div class="row texts">
					<input type="text" placeholder="A text or link for the phone" bind:value={text} onkeydown={(e) => e.key === 'Enter' && sendText()} />
					<button onclick={sendText} disabled={!text.trim()}>Send</button>
				</div>
			{/if}
		</section>

		<section class="card wide">
			<div class="row">
				<h2>Transfers</h2>
				<span class="grow"></span>
				{#if all.some(finished)}<button class="link" onclick={() => call('POST', '/api/files/clear').then(load)}>Clear finished</button>{/if}
			</div>
			{#if all.length === 0}
				<p class="muted">Nothing yet. On the phone: share anything to <b>Mira</b>, or Menu → <b>Send</b>.</p>
			{/if}
			{#each all as t (`${t.outgoing}-${t.id}`)}
				<div class="xfer">
					<span class="dir" title={t.outgoing ? 'to the phone' : 'from the phone'}>{t.outgoing ? '↑' : '↓'}</span>
					<div class="grow">
						<div class="name" title={t.path}>{t.text ?? t.name}</div>
						<div class="muted small" class:bad={t.status === 'failed'}>{line(t)}</div>
						{#if t.status === 'active' || (t.status === 'waiting' && t.done > 0)}
							<div class="bar"><span style:width="{pct(t)}%"></span></div>
						{/if}
					</div>
					{#if t.status === 'asking'}
						<button onclick={() => act(t.id, 'decline')}>Decline</button>
						<button class="primary" onclick={() => act(t.id, 'accept')}>Accept</button>
					{:else if !finished(t)}
						<button onclick={() => act(t.id, 'cancel')}>Cancel</button>
					{:else if !t.outgoing && t.status === 'done' && t.text === undefined}
						<button onclick={() => act(t.id, 'open')}>Open</button>
						<button onclick={() => act(t.id, 'reveal')}>Show in folder</button>
					{:else if t.text !== undefined && !t.outgoing}
						<button onclick={() => navigator.clipboard?.writeText(t.text ?? '')}>Copy</button>
					{/if}
				</div>
			{/each}
		</section>

		<section class="card">
			<h2>From phones</h2>
			<label class="field">
				Save in
				<div class="row">
					<input type="text" placeholder={info.default_folder} bind:value={folder} />
					<button onclick={() => save({ folder })}>Save</button>
				</div>
			</label>
			<p class="muted small">
				Now: <code>{info.folder}</code> · <button class="link" onclick={() => call('POST', '/api/files/0/folder')}>Open folder</button>
			</p>
			<label class="toggle">
				<input type="checkbox" checked={info.settings.ask} onchange={(e) => save({ ask: (e.currentTarget as HTMLInputElement).checked })} />
				Ask before accepting files from a phone
			</label>
			<p class="muted small">Off: your paired phones send straight in (a notification says what arrived).</p>
			<label class="toggle">
				<input type="checkbox" checked={info.settings.clipboard} onchange={(e) => save({ clipboard: (e.currentTarget as HTMLInputElement).checked })} />
				Texts and links go to the clipboard
			</label>
			<label class="toggle">
				<input type="checkbox" checked={info.settings.clipboard_to_phone ?? false} onchange={(e) => save({ clipboard_to_phone: (e.currentTarget as HTMLInputElement).checked })} />
				Clipboard to phone
			</label>
			<p class="muted small">Text you copy on this PC goes to the linked phone's clipboard (up to 8 KB; password managers' copies are skipped). The phone can refuse it in Settings → Continuity.</p>
			<label class="row field">
				Largest file
				<select value={info.settings.max_mb} onchange={(e) => save({ max_mb: Number((e.currentTarget as HTMLSelectElement).value) })}>
					{#each [...new Set([...sizes, info.settings.max_mb])].sort((a, b) => a - b) as m (m)}
						<option value={m}>{m >= 1024 ? `${m / 1024} GB` : `${m} MB`}</option>
					{/each}
				</select>
			</label>
			<p class="muted small">
				Files are checked for damage before they're saved, never replace a file you have (you get “photo (1).jpg”), and are never run on their own. {#if msg}<span class="ok">{msg}</span>{/if}
			</p>
		</section>
	</div>
{/if}

<style>
	.wide { grid-column: 1 / -1; }
	.grow { flex: 1; min-width: 0; }
	.small { font-size: 12px; }
	.bad { color: var(--bad); }
	.ok { color: var(--ok); }
	.drop { border: 2px dashed var(--line); border-radius: var(--radius); padding: 18px; text-align: center; margin: 10px 0; }
	.drop.on { border-color: var(--accent); background: var(--accent-soft); }
	.drop p { margin: 0 0 10px; }
	.button { display: inline-block; }
	.button:hover { border-color: var(--accent); }
	.pickdev select { flex: 1; }
	.texts { margin-top: 10px; }
	.texts input { font: inherit; }
	.xfer { display: flex; align-items: center; gap: 10px; padding: 10px 0; border-bottom: 1px solid var(--line); }
	.xfer:last-child { border-bottom: 0; }
	.xfer .bar { margin-top: 6px; }
	.dir { width: 26px; height: 26px; border-radius: 8px; display: grid; place-items: center; background: var(--row-hi); color: var(--ink); font-weight: 700; }
	.name { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
	.field { display: block; margin: 8px 0; }
	.field .row { margin-top: 6px; }
	.field input { font: inherit; }
	.toggle { display: flex; align-items: center; gap: 8px; margin-top: 12px; }
	select { width: auto; }
	.link { border: 0; background: transparent; color: var(--link); box-shadow: none; padding: 0; }
</style>
