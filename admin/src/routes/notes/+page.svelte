<script lang="ts">
	import { onMount } from 'svelte';

	type Item = { text: string; done: boolean };
	type Note = { id: string; title: string; items: Item[] };
	let notes = $state<Note[]>([]);
	let msg = $state('');
	let err = $state('');
	let dirty = $state(false);

	async function load() {
		notes = await fetch('/api/notes').then((r) => r.json());
		dirty = false;
	}
	onMount(() => {
		load();
		// Pick up ticks from phones while you're not editing.
		const t = setInterval(() => !dirty && load(), 2000);
		return () => clearInterval(t);
	});

	async function save() {
		err = msg = '';
		const r = await fetch('/api/notes', {
			method: 'PUT',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify($state.snapshot(notes))
		});
		const d = await r.json();
		if (d.error) err = d.error;
		else {
			msg = 'Saved. Phones update right away.';
			dirty = false;
		}
	}
	function addNote() {
		const id = `list-${Date.now().toString(36)}`;
		notes.push({ id, title: 'New list', items: [] });
		dirty = true;
	}
</script>

<div class="head">
	<h1>Checklists</h1>
	<div class="row">
		<button onclick={addNote}>+ New checklist</button>
		<button class="primary" disabled={!dirty} onclick={save}>Save</button>
	</div>
</div>
<p class="muted">Checklists live on this PC and sync to every phone. On the phone, add the Checklist widget to a screen.</p>
{#if err}<p class="error">{err}</p>{/if}
{#if msg}<p style="color:var(--ok)">{msg}</p>{/if}

<div class="grid">
	{#each notes as n, ni (n.id)}
		<section class="card">
			<div class="row">
				<input class="title" bind:value={n.title} oninput={() => (dirty = true)} />
				<button title="Delete checklist" onclick={() => { notes.splice(ni, 1); dirty = true; }}>🗑</button>
			</div>
			{#each n.items as it, i (i)}
				<div class="row item">
					<input type="checkbox" bind:checked={it.done} onchange={() => (dirty = true)} />
					<input class="txt" class:done={it.done} bind:value={it.text} oninput={() => (dirty = true)} />
					<button onclick={() => { n.items.splice(i, 1); dirty = true; }}>✕</button>
				</div>
			{/each}
			<button onclick={() => { n.items.push({ text: '', done: false }); dirty = true; }}>+ Item</button>
		</section>
	{/each}
</div>

<style>
	.head { display: flex; align-items: center; justify-content: space-between; }
	.head h1 { margin: 0; }
	.row { display: flex; align-items: center; gap: 8px; }
	.title { font: 600 16px 'Inter', sans-serif; flex: 1; border: 0; box-shadow: none; background: transparent; color: var(--text); padding: 4px 6px; border-radius: 8px; }
	.title:hover, .title:focus { box-shadow: inset 0 0 0 1px var(--line); }
	.item { margin: 4px 0; }
	.txt { flex: 1; font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); }
	.done { text-decoration: line-through; color: var(--muted); }
	section { display: flex; flex-direction: column; gap: 6px; }
</style>
