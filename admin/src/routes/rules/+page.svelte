<script lang="ts">
	import ActionEditor from '#lib/ActionEditor.svelte';
	import { api, type Action, type LiveState } from '#lib/api.js';
	import { onMount } from 'svelte';

	type Trigger = Record<string, unknown> & { type: string };
	type Rule = { id: string; name: string; enabled: boolean; trigger: Trigger; actions: Action[] };

	let rules = $state<Rule[]>([]);
	let dirty = $state(false);
	let msg = $state('');
	let err = $state('');
	let live = $state<LiveState | null>(null);

	const TRIGGERS: Record<string, string> = {
		app_focused: 'An app is focused',
		app_unfocused: 'An app loses focus',
		phone_connected: 'A phone connects',
		phone_disconnected: 'A phone disconnects',
		time: 'At a time of day',
		webhook: 'A webhook is received',
		notification: 'A desktop notification arrives',
		obs_recording: 'OBS recording starts/stops',
		obs_streaming: 'OBS stream starts/stops',
		mqtt: 'An MQTT message arrives'
	};
	const DEFAULT_T: Record<string, Trigger> = {
		app_focused: { type: 'app_focused', app: '' },
		app_unfocused: { type: 'app_unfocused', app: '' },
		phone_connected: { type: 'phone_connected' },
		phone_disconnected: { type: 'phone_disconnected' },
		time: { type: 'time', at: '09:00', days: [] },
		webhook: { type: 'webhook', name: '' },
		notification: { type: 'notification', app: '', contains: '' },
		obs_recording: { type: 'obs_recording', on: true },
		obs_streaming: { type: 'obs_streaming', on: true },
		mqtt: { type: 'mqtt', topic: '', payload: null }
	};
	const DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

	async function load() {
		rules = await fetch('/api/rules').then((r) => r.json());
		dirty = false;
	}
	onMount(() => {
		load();
		api.state().then((s) => (live = s));
	});
	const targets = $derived(
		live ? [...live.audio.outputs, ...live.audio.inputs, ...live.audio.apps].map((s) => ({ id: s.id, label: s.label })) : []
	);

	async function save() {
		err = msg = '';
		const clean = $state.snapshot(rules).map((r) => {
			const t = { ...r.trigger } as Record<string, unknown>;
			for (const k of ['app', 'contains']) if (t[k] === '') delete t[k];
			return { ...r, trigger: t };
		});
		const d = await fetch('/api/rules', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(clean) }).then((r) => r.json());
		if (d.error) err = d.error;
		else {
			msg = 'Saved. Rules are live.';
			dirty = false;
		}
	}
	async function test(r: Rule) {
		err = msg = '';
		try {
			for (const a of $state.snapshot(r.actions)) await api.run(a as Action);
			msg = `Ran “${r.name}”.`;
		} catch (e) {
			err = (e as Error).message;
		}
	}
	function add() {
		rules.push({ id: `rule-${Date.now().toString(36)}`, name: 'New rule', enabled: true, trigger: structuredClone(DEFAULT_T.app_focused), actions: [{ type: 'toast', text: 'Hello' }] });
		dirty = true;
	}
</script>

<div class="head">
	<h1>Rules</h1>
	<div class="row">
		<button onclick={add}>+ New rule</button>
		<button class="primary" disabled={!dirty} onclick={save}>Save</button>
	</div>
</div>
<p class="muted">When something happens on this PC, do something: switch the phone's screen, mute the mic, start a scene, call a webhook…</p>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p style="color:var(--ok)">{msg}</p>{/if}
{#if rules.length === 0}<p class="muted">No rules yet.</p>{/if}

{#each rules as r, ri (r.id)}
	<section class="card rule" class:off={!r.enabled} oninput={() => (dirty = true)} onchange={() => (dirty = true)}>
		<div class="row">
			<input class="name" bind:value={r.name} />
			<label class="inline"><input type="checkbox" bind:checked={r.enabled} /> On</label>
			<button onclick={() => test(r)}>▶ Test</button>
			<button onclick={() => { rules.splice(ri, 1); dirty = true; }}>Delete</button>
		</div>
		<div class="row when">
			<b>When</b>
			<select value={r.trigger.type} onchange={(e) => (r.trigger = structuredClone(DEFAULT_T[(e.currentTarget as HTMLSelectElement).value]))}>
				{#each Object.entries(TRIGGERS) as [k, v] (k)}<option value={k}>{v}</option>{/each}
			</select>
			{#if r.trigger.type === 'app_focused' || r.trigger.type === 'app_unfocused'}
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
				<code class="small">POST 127.0.0.1:7700/hooks/{r.trigger.name || 'name'}</code>
			{:else if r.trigger.type === 'notification'}
				<input type="text" placeholder="from app (optional)" bind:value={r.trigger.app} />
				<input type="text" placeholder="containing (optional)" bind:value={r.trigger.contains} />
			{:else if r.trigger.type === 'mqtt'}
				<input type="text" placeholder="topic (+ and # allowed)" bind:value={r.trigger.topic} />
				<input type="text" placeholder="payload equals (optional)" value={(r.trigger.payload as string) ?? ''}
					oninput={(e) => { const v = (e.currentTarget as HTMLInputElement).value; r.trigger.payload = v === '' ? null : v; dirty = true; }} />
			{:else if r.trigger.type === 'obs_recording' || r.trigger.type === 'obs_streaming'}
				<select bind:value={r.trigger.on}><option value={true}>starts</option><option value={false}>stops</option></select>
			{/if}
		</div>
		<b>Then</b>
		<div class="actions">
			{#each r.actions as _, ai (ai)}
				<ActionEditor bind:action={r.actions[ai]} {targets} onremove={() => { r.actions.splice(ai, 1); dirty = true; }} />
			{/each}
			<button onclick={() => { r.actions.push({ type: 'toast', text: '' }); dirty = true; }}>+ Add action</button>
		</div>
	</section>
{/each}

<style>
	.head { display: flex; align-items: center; justify-content: space-between; }
	.head h1 { margin: 0; }
	.row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
	.rule { display: flex; flex-direction: column; gap: 10px; margin-bottom: 14px; }
	.rule.off { opacity: 0.6; }
	.name { font: 650 16px system-ui; flex: 1; border: 1px solid transparent; background: transparent; color: var(--text); padding: 4px 6px; border-radius: 8px; }
	.name:hover, .name:focus { border-color: var(--line); }
	.inline { display: flex; align-items: center; gap: 4px; font-size: 13px; }
	.day { font-size: 12px; }
	.when select, .when input[type='text'], .when input[type='time'] { font: inherit; padding: 6px 8px; border-radius: 8px; border: 1px solid var(--line); background: var(--bg); color: var(--text); }
	.actions { display: flex; flex-direction: column; gap: 8px; }
	.small { font-size: 12px; }
</style>
