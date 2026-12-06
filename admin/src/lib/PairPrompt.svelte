<script lang="ts">
	// A phone wants to pair: it shows a 6-digit code, the PC's user types it
	// here. Shown on every page while a request waits (the daemon also
	// raises a desktop notification). Nothing is trusted until the code
	// matches; three wrong codes reject the request.
	import { onMount } from 'svelte';

	type Req = { id: number; name: string; path: string; addr: string; fingerprint: string; expires_in: number; tries_left: number };

	let reqs = $state<Req[]>([]);
	let codes = $state<Record<number, string>>({});
	let msg = $state<Record<number, string>>({});
	let done = $state('');
	let hidden = $state<number[]>([]);

	async function poll() {
		try {
			const r = await fetch('/api/pair');
			if (r.ok) reqs = ((await r.json()).requests ?? []) as Req[];
		} catch {
			/* daemon restarting */
		}
	}
	onMount(() => {
		poll();
		const t = setInterval(poll, 1500);
		return () => clearInterval(t);
	});

	async function post(path: string, body: unknown) {
		const r = await fetch(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
		const d = await r.json().catch(() => ({}));
		return { ok: r.ok, d };
	}
	async function confirmCode(q: Req) {
		const code = (codes[q.id] ?? '').replace(/\D/g, '');
		if (code.length !== 6) {
			msg[q.id] = 'Type the 6 digits shown on the phone.';
			return;
		}
		const { ok, d } = await post('/api/pair/confirm', { id: q.id, code });
		if (ok) {
			done = `Paired ${d.name ?? q.name}.`;
			setTimeout(() => (done = ''), 4000);
		} else msg[q.id] = d.error ?? 'Failed';
		codes[q.id] = '';
		poll();
	}
	async function decline(q: Req) {
		await post('/api/pair/reject', { id: q.id });
		poll();
	}
	const fp = (s: string) => s.match(/.{1,4}/g)?.join(' ') ?? s;
	const visible = $derived(reqs.filter((q) => !hidden.includes(q.id)));
</script>

{#if visible.length}
	<div class="veil" role="dialog" aria-modal="true" aria-label="Pair a phone">
		<div class="box card">
			<h2>A phone wants to pair</h2>
			<p class="muted">Type the code shown on the phone. Only pair a phone you are holding.</p>
			{#each visible as q (q.id)}
				<div class="req">
					<div class="who">
						<b>{q.name}</b>
						<span class="muted small">over {q.path === 'usb' ? 'USB' : `Wi-Fi from ${q.addr}`} · key {fp(q.fingerprint)} · {q.expires_in}s left · {q.tries_left} tries</span>
					</div>
					<form class="row" onsubmit={(e) => (e.preventDefault(), confirmCode(q))}>
						<!-- svelte-ignore a11y_autofocus -->
						<input
							class="code"
							inputmode="numeric"
							autocomplete="off"
							maxlength="7"
							placeholder="123 456"
							autofocus
							bind:value={codes[q.id]}
						/>
						<button class="primary" type="submit">Pair</button>
						<button type="button" onclick={() => decline(q)}>Decline</button>
						<button type="button" class="ghost" onclick={() => (hidden = [...hidden, q.id])}>Later</button>
					</form>
					{#if msg[q.id]}<p class="error small">{msg[q.id]}</p>{/if}
				</div>
			{/each}
		</div>
	</div>
{/if}
{#if done}<div class="toast card">{done}</div>{/if}

<style>
	.veil { position: fixed; inset: 0; background: rgb(0 0 0 / 0.6); backdrop-filter: blur(14px); display: grid; place-items: center; z-index: 50; animation: fade 0.25s var(--ease); }
	.box { width: min(560px, 92vw); padding: 28px; border-radius: 32px; box-shadow: inset 0 1px 0 var(--sheen), 0 30px 80px rgb(0 0 0 / 0.6); animation: rise 0.32s var(--ease); }
	.box h2 { font: 700 22px/1.2 'Inter', sans-serif; letter-spacing: -0.01em; text-transform: none; color: var(--ink); margin-bottom: 6px; }
	@keyframes fade { from { opacity: 0; } }
	@keyframes rise { from { opacity: 0; transform: translateY(16px) scale(0.97); } }
	.req { border-top: 1px solid var(--line); padding: 12px 0 4px; }
	.who { display: flex; flex-direction: column; gap: 2px; margin-bottom: 8px; }
	.row { display: flex; gap: 8px; align-items: center; }
	.code { font: 700 24px/1.2 'JetBrains Mono', ui-monospace, monospace; letter-spacing: 0.12em; width: 10ch; text-align: center; }
	.small { font-size: 12px; }
	.ghost { box-shadow: none; background: transparent; color: var(--muted); }
	.toast { position: fixed; right: 20px; bottom: 20px; z-index: 51; padding: 14px 20px; border-radius: 99px; color: var(--ink); animation: rise 0.32s var(--ease); }
</style>
