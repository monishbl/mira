<script lang="ts">
	import { onMount } from 'svelte';
	// Questions and permission prompts waiting now: the same cards as on the
	// phone. For apps without a question box of their own this page is the box.
	type Opt = { label: string; description: string };
	type Q = { question: string; header: string; options: Opt[]; multi: boolean };
	type Ask = { id: string; agent: string; project: string; kind: string; title: string; preview: string; questions: Q[]; can_always: boolean };
	type Item = { who: string; in_terminal: boolean; ask: { ask: Ask; scopes: { index: number; label: string; detail: string }[]; risk: string; risk_label: string; why: string } };
	let items = $state<Item[] | null>(null);
	let picked = $state<Record<string, string[]>>({});
	let typed = $state<Record<string, string>>({});
	let error = $state('');
	let busy = $state('');
	const touched = new Set<string>();

	async function load() {
		const r = await fetch('/api/asks').catch(() => null);
		if (r?.ok) items = (await r.json()).asks;
	}
	onMount(() => {
		load();
		const t = setInterval(load, 1000);
		return () => clearInterval(t);
	});
	const post = (id: string, answer: unknown) =>
		fetch(`/api/asks/${encodeURIComponent(id)}`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ answer }) });
	// Started on it: it stays up instead of going back after a few seconds.
	function touch(id: string) {
		if (touched.has(id)) return;
		touched.add(id);
		post(id, null).catch(() => {});
	}
	const key = (id: string, i: number) => `${id}:${i}`;
	function pick(a: Ask, i: number, label: string) {
		touch(a.id);
		const k = key(a.id, i);
		const cur = picked[k] ?? [];
		if (a.questions[i].multi) picked[k] = cur.includes(label) ? cur.filter((l) => l !== label) : [...cur, label];
		else {
			picked[k] = [label];
			typed[k] = '';
		}
	}
	function answerOf(a: Ask, i: number) {
		const k = key(a.id, i);
		const own = (typed[k] ?? '').trim();
		if (!a.questions[i].multi && own) return own;
		// In the order offered, as every agent's own box gives them.
		return [...a.questions[i].options.map((o) => o.label).filter((l) => (picked[k] ?? []).includes(l)), ...(own ? [own] : [])].join(', ');
	}
	const ready = (a: Ask) => a.questions.every((_, i) => answerOf(a, i) !== '');
	async function send(a: Ask, answer: unknown) {
		busy = a.id;
		error = '';
		const r = await post(a.id, answer).catch(() => null);
		if (!r) error = "Mira isn't answering. Is it still running on this PC?";
		else if (!r.ok) error = await r.text();
		await load();
		busy = '';
	}
	const sendAnswers = (a: Ask) => send(a, { Answers: a.questions.map((q, i) => [q.question, answerOf(a, i)]) });
</script>

<h1>AI questions</h1>
<p class="muted">What your AI apps are asking right now. Answer here or on the phone: the first answer counts, and the other side closes.</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if items && items.length === 0}
	<section class="card"><p class="muted">Nothing is waiting for you. This page updates by itself.</p></section>
{/if}
{#each items ?? [] as it (it.ask.ask.id)}
	{@const a = it.ask.ask}
	<section class="card ask">
		<p class="muted small">{[it.who, a.project].filter(Boolean).join(' · ')}</p>
		<h2 class="title">{a.title}</h2>
		{#if it.in_terminal}
			<p class="muted">{it.who} is showing this in its own window now. Answer it there.</p>
		{:else if a.kind === 'question'}
			{#each a.questions as q, i (i)}
				<fieldset>
					<legend>{q.question}</legend>
					{#each q.options as o (o.label)}
						<label class="opt">
							<input type={q.multi ? 'checkbox' : 'radio'} name={key(a.id, i)} checked={(picked[key(a.id, i)] ?? []).includes(o.label)} onchange={() => pick(a, i, o.label)} />
							<span><b>{o.label}</b>{#if o.description}<br /><span class="muted small">{o.description}</span>{/if}</span>
						</label>
					{/each}
					<input class="txt" placeholder={q.options.length ? 'Or type your own answer' : 'Your answer'} aria-label={`Your own answer to: ${q.question}`} value={typed[key(a.id, i)] ?? ''}
						oninput={(e) => { touch(a.id); typed[key(a.id, i)] = e.currentTarget.value; if (!q.multi && e.currentTarget.value.trim()) picked[key(a.id, i)] = []; }} />
				</fieldset>
			{/each}
			<div class="row">
				<button class="primary" disabled={!ready(a) || busy === a.id} onclick={() => sendAnswers(a)}>Send {a.questions.length > 1 ? 'answers' : 'answer'}</button>
				<button disabled={busy === a.id} onclick={() => send(a, 'Deny')}>Skip</button>
			</div>
		{:else}
			{#if it.ask.risk_label}<span class="badge" class:danger={it.ask.risk === 'danger'}>{it.ask.risk_label}</span>{/if}
			{#if it.ask.why}<p class="error">{it.ask.why}</p>{/if}
			{#if a.preview}<pre class="snippet">{a.preview}</pre>{/if}
			<div class="row">
				{#if a.kind === 'plan'}
					<button class="primary" disabled={busy === a.id} onclick={() => send(a, 'Approve')}>Approve plan</button>
					<button disabled={busy === a.id} onclick={() => send(a, 'KeepPlanning')}>Keep planning</button>
				{:else}
					<button class="primary" disabled={busy === a.id} onclick={() => send(a, 'Allow')}>Allow once</button>
					{#each it.ask.scopes as s (s.index)}
						<button disabled={busy === a.id} title={s.detail} onclick={() => send(a, { AlwaysAllowAt: s.index })}>Always allow: {s.label}</button>
					{/each}
					<button disabled={busy === a.id} onclick={() => send(a, 'Deny')}>Deny</button>
				{/if}
			</div>
		{/if}
	</section>
{/each}

<style>
	.ask { max-width: 720px; margin-bottom: 14px; }
	.title { font-size: 18px; text-transform: none; letter-spacing: 0; font-family: inherit; color: inherit; margin: 2px 0 12px; }
	fieldset { border: 0; padding: 0; margin: 0 0 16px; }
	legend { font-weight: 600; margin-bottom: 8px; padding: 0; }
	.opt { display: flex; gap: 10px; align-items: flex-start; padding: 8px 0; cursor: pointer; }
	.opt input { margin-top: 3px; }
	fieldset .txt { width: 100%; margin-top: 6px; }
	pre { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 320px; overflow: auto; }
	.danger { background: #7a1f1f; color: #fff; }
	.row { flex-wrap: wrap; gap: 8px; }
</style>
