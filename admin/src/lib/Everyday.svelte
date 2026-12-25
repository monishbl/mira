<script lang="ts">
	import { onMount } from 'svelte';
	import { api } from '#lib/api.js';

	type Account = { provider: string; name: string };
	type Cfg = Record<string, any>;
	let svc = $state<{ services: { id: string; name: string; available: boolean }[]; accounts: Account[]; stremio: string | null; twitch: { ready: boolean; name: string | null } } | null>(null);
	let code = $state<{ code: string; url: string } | null>(null);
	let saved = $state<Cfg>({});
	let feeds = $state<Record<string, { status: string }>>({});
	let msg = $state('');
	let err = $state('');
	let f = $state({ news: '', podcasts: '', markets: '', leagues: '', teams: '', todoist: '', habits: '', notes: '' });
	let web = $state<Record<string, { url: string; user: string; password: string }>>({ qbittorrent: { url: '', user: '', password: '' }, transmission: { url: '', user: '', password: '' } });
	let plex = $state({ url: '', token: '' });
	let books = $state({ url: '', token: '' });
	let slack = $state('');
	let player = $state({ mpv: '', vlc: '', vlc_url: '' });
	let hosts = $state('');
	let box = $state({ kind: 'imap.gmail.com', host: '', user: '', password: '' });
	let login = $state({ email: '', password: '' });
	let client = $state<Record<string, { id: string; secret: string }>>({ microsoft: { id: '', secret: '' }, google: { id: '', secret: '' }, twitch: { id: '', secret: '' } });

	const lines = (s: string) => s.split(/[\n,]/).map((x) => x.trim()).filter(Boolean);
	const NEWS = [['BBC', 'https://feeds.bbci.co.uk/news/rss.xml'], ['The Hindu', 'https://www.thehindu.com/news/feeder/default.rss'], ['Hacker News', 'https://news.ycombinator.com/rss'], ['The Verge', 'https://www.theverge.com/rss/index.xml']];
	const LEAGUES = [['Premier League', 'soccer/eng.1'], ['Champions League', 'soccer/uefa.champions'], ['La Liga', 'soccer/esp.1'], ['IPL', 'cricket/8048'], ['NBA', 'basketball/nba'], ['NFL', 'football/nfl']];
	const MAIL = [['imap.gmail.com', 'Gmail'], ['imap.mail.me.com', 'iCloud'], ['imap.mail.yahoo.com', 'Yahoo'], ['', 'Other']];

	async function load() {
		svc = await fetch('/api/everyday').then((r) => (r.ok ? r.json() : null)).catch(() => null);
		const c = (await api.config().catch(() => null)) as unknown as { integrations?: { everyday?: Cfg } } | null;
		if (svc?.twitch.name) code = null;
		saved = c?.integrations?.everyday ?? {};
		f = { news: (saved.news ?? []).join('\n'), podcasts: (saved.podcasts ?? []).join('\n'), markets: (saved.markets ?? []).join(', '), leagues: (saved.sports?.leagues ?? []).join(', '), teams: (saved.sports?.teams ?? []).join(', '), todoist: saved.todoist ?? '', habits: (saved.habits ?? []).join('\n'), notes: (saved.notes ?? []).join('\n') };
		for (const id of ['qbittorrent', 'transmission']) web[id] = { url: saved[id]?.url ?? '', user: saved[id]?.user ?? '', password: saved[id]?.password ?? '' };
		plex = { url: saved.plex?.url ?? '', token: saved.plex?.token ?? '' };
		books = { url: saved.audiobookshelf?.url ?? '', token: saved.audiobookshelf?.token ?? '' };
		slack = saved.slack ?? '';
		player = { mpv: saved.player?.mpv ?? '', vlc: saved.player?.vlc ?? '', vlc_url: saved.player?.vlc_url ?? '' };
		hosts = (saved.home?.hosts ?? []).join(', ');
		for (const id of ['microsoft', 'google', 'twitch']) client[id] = { id: saved.clients?.[id]?.id ?? '', secret: saved.clients?.[id]?.secret ?? '' };
	}
	async function status() {
		feeds = (await fetch('/api/feeds').then((r) => r.json()).catch(() => null))?.feeds ?? feeds;
	}
	onMount(() => {
		load();
		status();
		const t = setInterval(status, 5000);
		return () => clearInterval(t);
	});

	async function change(what: string, edit: (e: Cfg) => void) {
		msg = err = '';
		try {
			const { config, rev } = await api.configRev();
			const c = config as unknown as Record<string, any>;
			const e: Cfg = { ...(c.integrations?.everyday ?? {}) };
			edit(e);
			c.integrations = { ...(c.integrations ?? {}), everyday: e };
			await api.saveConfig(c as never, rev);
			msg = `${what} saved.`;
		} catch (e) {
			err = (e as Error).message;
		}
		await load();
	}
	const list = (key: string, what: string, text: string) =>
		change(what, (e) => {
			if (lines(text).length) e[key] = lines(text);
			else delete e[key];
		});
	const saveSports = () =>
		change('Scores', (e) => {
			if (lines(f.leagues).length) e.sports = { leagues: lines(f.leagues), teams: lines(f.teams) };
			else delete e.sports;
		});
	const saveTodoist = (token: string) =>
		change('Todoist', (e) => {
			if (token.trim()) e.todoist = token.trim();
			else delete e.todoist;
		});
	async function addBox() {
		const b = { host: box.kind || box.host.trim(), user: box.user.trim(), password: box.password.replace(/\s/g, box.kind === 'imap.gmail.com' ? '' : ' ') };
		await change('Mailbox', (e) => (e.mailboxes = [...(e.mailboxes ?? []), b]));
		if (!err) box = { ...box, user: '', password: '' };
	}
	const dropBox = (n: number) =>
		change('Mailboxes', (e) => {
			e.mailboxes = (e.mailboxes ?? []).filter((_: unknown, i: number) => i !== n);
			if (!e.mailboxes.length) delete e.mailboxes;
		});
	const saveClient = (id: string) =>
		change('Client ID', (e) => {
			const all = { ...(e.clients ?? {}) };
			const c = client[id];
			if (c.id.trim()) all[id] = { id: c.id.trim(), ...(c.secret.trim() ? { secret: c.secret.trim() } : {}) };
			else delete all[id];
			e.clients = all;
		});
	const saveWeb = (id: string, name: string, on: boolean) =>
		change(name, (e) => {
			if (on) e[id] = { ...$state.snapshot(web[id]), url: web[id].url.trim() || (id === 'transmission' ? 'http://127.0.0.1:9091' : 'http://127.0.0.1:8080') };
			else delete e[id];
		});
	const put = (key: string, what: string, value: unknown) =>
		change(what, (e) => {
			if (value) e[key] = value;
			else delete e[key];
		});
	const server = (v: { url: string; token: string }) => ({ url: v.url.trim(), token: v.token.trim() });
	const savePlayer = (v: { mpv: string; vlc: string; vlc_url: string }) =>
		put('player', 'Video player', v.mpv.trim() || v.vlc ? { mpv: v.mpv.trim(), vlc: v.vlc, vlc_url: v.vlc_url.trim() } : null);
	async function call(url: string, method: string, body?: unknown, done = '') {
		msg = err = '';
		const r = await fetch(url, { method, headers: body ? { 'content-type': 'application/json' } : {}, body: body ? JSON.stringify(body) : undefined }).catch(() => null);
		if (!r) err = "Mira isn't answering.";
		else if (!r.ok) err = await r.text();
		else msg = done;
		await load();
	}
	async function twitchIn() {
		msg = err = '';
		const r = await fetch('/api/everyday/twitch', { method: 'POST' }).catch(() => null);
		if (!r?.ok) {
			err = r ? await r.text() : "Mira isn't answering.";
			return;
		}
		code = await r.json();
		// Twitch says yes to Mira, not to this page: look until it did.
		// (Only this: a full reload would wipe what's being typed elsewhere.)
		const t = setInterval(async () => {
			const now = await fetch('/api/everyday').then((r) => (r.ok ? r.json() : null)).catch(() => null);
			if (!now?.twitch.name) return;
			clearInterval(t);
			svc = now;
			code = null;
			msg = 'Twitch connected.';
		}, 4000);
		setTimeout(() => clearInterval(t), 30 * 60_000);
	}
	async function stremioIn() {
		await call('/api/everyday/stremio', 'POST', $state.snapshot(login), 'Stremio connected.');
		login.password = '';
	}
	const badge = (id: string, on: unknown) => (!on ? 'off' : feeds[id]?.status || 'on');
	const add = (text: string, x: string) => (lines(text).includes(x) ? text : [...lines(text), x].join(text.includes('\n') || x.startsWith('http') ? '\n' : ', '));
</script>

{#if msg}<p class="small ok">{msg}</p>{/if}
{#if err}<p class="small err">{err}</p>{/if}
<p class="muted small">Put these on the phone from its gallery (hold an empty spot → Add). Each one only runs while its card is on the phone's screens.</p>

<section class="card day">
	<div class="row"><h2>Microsoft and Google accounts</h2><span class="grow"></span><span class="badge" class:off={!svc?.accounts.length}>{svc?.accounts.length ? `${svc.accounts.length} connected` : 'off'}</span></div>
	<p class="muted">One sign-in brings your unread mail, tasks and calendar to the phone. It happens in this PC's browser; Mira never sees your password.</p>
	{#each svc?.accounts ?? [] as a (a.provider + a.name)}
		<div class="row"><span class="grow">{a.name} <span class="muted small">{a.provider === 'google' ? 'Google' : 'Microsoft'}</span></span>
			<button onclick={() => call('/api/everyday/signout', 'POST', a, 'Signed out.')}>Sign out</button></div>
	{/each}
	<div class="row">
		{#each svc?.services ?? [] as s (s.id)}
			{#if s.available}<a class="btn" href="/api/oauth/start?service={s.id}">Sign in with {s.name}</a>
			{:else}<button disabled title="Mira isn't registered with {s.name} yet; you can use your own client ID below">Sign in with {s.name}</button>{/if}
		{/each}
	</div>
	<details class="small">
		<summary>Use your own client ID</summary>
		{#each svc?.services ?? [] as s (s.id)}
			<div class="row"><span class="name">{s.name}</span>
				<input class="txt" bind:value={client[s.id].id} placeholder="client ID" />
				{#if s.id === 'google'}<input class="txt sm" type="password" bind:value={client[s.id].secret} placeholder="client secret" />{/if}
				<button onclick={() => saveClient(s.id)}>Save</button></div>
		{/each}
		<p class="muted">Redirect address: <code>http://localhost/api/oauth/callback</code> for Microsoft; a Google “Desktop app” needs none.</p>
	</details>
</section>

<section class="card day">
	<div class="row"><h2>Mail with an app password</h2><span class="grow"></span><span class="badge" class:off={!saved.mailboxes?.length}>{badge('day:mail', saved.mailboxes?.length)}</span></div>
	<p class="muted">For Gmail, iCloud, Yahoo and any other mailbox with IMAP. It needs an <b>app password</b>, not your normal one:
		<a href="https://myaccount.google.com/apppasswords" target="_blank" rel="noreferrer">Gmail</a> ·
		<a href="https://account.apple.com" target="_blank" rel="noreferrer">iCloud</a> ·
		<a href="https://login.yahoo.com/account/security" target="_blank" rel="noreferrer">Yahoo</a>. Outlook.com needs the Microsoft sign-in above.</p>
	{#each saved.mailboxes ?? [] as b, n (n)}
		<div class="row"><span class="grow">{b.user} <span class="muted small">{b.host}</span></span><button onclick={() => dropBox(n)}>Remove</button></div>
	{/each}
	<div class="row">
		<select class="txt xs" bind:value={box.kind}>{#each MAIL as [host, name] (name)}<option value={host}>{name}</option>{/each}</select>
		{#if !box.kind}<input class="txt sm" bind:value={box.host} placeholder="imap.example.com" />{/if}
		<input class="txt sm" bind:value={box.user} placeholder="you@example.com" />
		<input class="txt sm" type="password" bind:value={box.password} placeholder="app password" />
		<button class="primary" disabled={!box.user.trim() || !box.password || !(box.kind || box.host.trim())} onclick={addBox}>Add</button>
	</div>
</section>

<section class="card day">
	<div class="row"><h2>Todoist</h2><span class="grow"></span><span class="badge" class:off={!saved.todoist}>{badge('day:tasks', saved.todoist)}</span></div>
	<p class="muted">Today's and late tasks; a tap ticks one off. Copy your token from <a href="https://app.todoist.com/app/settings/integrations/developer" target="_blank" rel="noreferrer">Todoist → Settings → Integrations → Developer</a>.</p>
	<div class="row"><input class="txt" type="password" bind:value={f.todoist} placeholder="API token" />
		<button class="primary" disabled={!f.todoist.trim()} onclick={() => saveTodoist(f.todoist)}>Save</button>
		{#if saved.todoist}<button onclick={() => saveTodoist('')}>Turn off</button>{/if}</div>
</section>

<section class="card day">
	<div class="row"><h2>Stremio</h2><span class="grow"></span><span class="badge" class:off={!svc?.stremio}>{svc?.stremio ? 'connected' : 'off'}</span></div>
	<p class="muted">Continue watching and new episodes of the series in your library; a tap opens them in Stremio on this PC. Your password is only used to sign in and isn't kept. Signed up with Facebook or Apple? Set a password on Stremio's website first.</p>
	{#if svc?.stremio}
		<div class="row"><span class="grow">{svc.stremio}</span><button onclick={() => call('/api/everyday/stremio', 'DELETE', undefined, 'Signed out of Stremio.')}>Sign out</button></div>
	{:else}
		<div class="row"><input class="txt sm" bind:value={login.email} placeholder="email" autocomplete="off" />
			<input class="txt sm" type="password" bind:value={login.password} placeholder="password" autocomplete="off" />
			<button class="primary" disabled={!login.email.trim() || !login.password} onclick={stremioIn}>Sign in</button></div>
	{/if}
</section>

<section class="card day">
	<div class="row"><h2>Twitch: who you follow</h2><span class="grow"></span><span class="badge" class:off={!svc?.twitch.name}>{svc?.twitch.name ? badge('day:twitch', true) : 'off'}</span></div>
	<p class="muted">Shows which channels you follow are live. New videos from your YouTube subscriptions come with the Google sign-in above.</p>
	{#if svc?.twitch.name}
		<div class="row"><span class="grow">{svc.twitch.name}</span><button onclick={() => call('/api/everyday/twitch', 'DELETE', undefined, 'Signed out of Twitch.')}>Sign out</button></div>
	{:else if code}
		<p>Open <a href={code.url} target="_blank" rel="noreferrer">twitch.tv/activate</a> and check that it shows <b>{code.code}</b>.</p>
	{:else if svc?.twitch.ready}
		<div class="row"><button class="primary" onclick={twitchIn}>Sign in with Twitch</button></div>
	{/if}
	{#if !svc?.twitch.name}
		<details class="small"><summary>Use your own client ID</summary>
			<div class="row"><input class="txt" bind:value={client.twitch.id} placeholder="client ID of a Public app from dev.twitch.tv/console" /><button onclick={() => saveClient('twitch')}>Save</button></div></details>
	{/if}
</section>

<section class="card day">
	<div class="row"><h2>Plex</h2><span class="grow"></span><span class="badge" class:off={!saved.plex}>{badge('day:plex', saved.plex)}</span></div>
	<p class="muted">What's playing on your server and what to go on with. <a href="https://support.plex.tv/articles/204059436-finding-an-authentication-token-x-plex-token/" target="_blank" rel="noreferrer">How to find your token</a>.</p>
	<div class="row"><input class="txt sm" bind:value={plex.url} placeholder="http://127.0.0.1:32400" /><input class="txt sm" type="password" bind:value={plex.token} placeholder="X-Plex-Token" />
		<button class="primary" disabled={!plex.token.trim()} onclick={() => put('plex', 'Plex', server(plex))}>Save</button>
		{#if saved.plex}<button onclick={() => put('plex', 'Plex', null)}>Turn off</button>{/if}</div>
</section>

<section class="card day">
	<div class="row"><h2>mpv and VLC</h2><span class="grow"></span><span class="badge" class:off={!saved.player}>{badge('day:player', saved.player)}</span></div>
	<p class="muted">Subtitles, audio track, speed, skipping and full screen. For Netflix and other video in a browser, use the Now Playing card: it can play and pause whatever the browser reports to the PC, with nothing to set up here.</p>
	<div class="row"><span class="name">mpv</span><input class="txt" bind:value={player.mpv} placeholder="/tmp/mpv-socket" /><span class="muted small">the same as <code>input-ipc-server</code> in mpv.conf</span></div>
	<div class="row"><span class="name">VLC</span><input class="txt sm" type="password" bind:value={player.vlc} placeholder="Lua HTTP password" autocomplete="off" /><input class="txt sm" bind:value={player.vlc_url} placeholder="http://127.0.0.1:8080" /></div>
	<p class="muted small">In VLC: Preferences → All → Interface → Main interfaces, tick Web; then set the password under Lua.</p>
	<div class="row"><button class="primary" disabled={!player.mpv.trim() && !player.vlc} onclick={() => savePlayer(player)}>Save</button>
		{#if saved.player}<button onclick={() => savePlayer({ mpv: '', vlc: '', vlc_url: '' })}>Turn off</button>{/if}</div>
</section>

<section class="card day">
	<div class="row"><h2>Audiobookshelf</h2><span class="grow"></span><span class="badge" class:off={!saved.audiobookshelf}>{badge('day:books', saved.audiobookshelf)}</span></div>
	<p class="muted">Audiobooks and podcasts you're in the middle of, with the time left. Make a key in Audiobookshelf → Settings → API Keys.</p>
	<div class="row"><input class="txt sm" bind:value={books.url} placeholder="http://127.0.0.1:13378" /><input class="txt sm" type="password" bind:value={books.token} placeholder="API key" autocomplete="off" />
		<button class="primary" disabled={!books.token.trim()} onclick={() => put('audiobookshelf', 'Audiobookshelf', server(books))}>Save</button>
		{#if saved.audiobookshelf}<button onclick={() => put('audiobookshelf', 'Audiobookshelf', null)}>Turn off</button>{/if}</div>
</section>

<section class="card day">
	<div class="row"><h2>Slack</h2><span class="grow"></span><span class="badge" class:off={!saved.slack}>{saved.slack ? 'on' : 'off'}</span></div>
	<p class="muted">Set your status in one tap and see the newest messages sent to you. Make an app for yourself at <a href="https://api.slack.com/apps" target="_blank" rel="noreferrer">api.slack.com/apps</a>, give it the User Token Scopes <code>users.profile:read</code>, <code>users.profile:write</code>, <code>dnd:write</code> and <code>search:read</code>, install it, and copy the User OAuth Token.</p>
	<div class="row"><input class="txt" type="password" bind:value={slack} placeholder="xoxp-…" autocomplete="off" /><button class="primary" disabled={!slack.trim()} onclick={() => put('slack', 'Slack', slack.trim())}>Save</button>
		{#if saved.slack}<button onclick={() => put('slack', 'Slack', null)}>Turn off</button>{/if}</div>
</section>

<section class="card day">
	<div class="row"><h2>Lights and plugs</h2><span class="grow"></span><span class="badge" class:off={!saved.home}>{badge('day:home', saved.home)}</span></div>
	<p class="muted">TP-Link Kasa devices, and Govee lights with <b>LAN Control</b> turned on in the Govee app, switched directly over your home network. For Tapo, Tuya, Hue and the rest, use Home Assistant.</p>
	<div class="row"><input class="txt" bind:value={hosts} placeholder="addresses it doesn't find (optional): 192.168.1.40" /><button class="primary" onclick={() => put('home', 'Lights and plugs', { find: true, hosts: lines(hosts) })}>{saved.home ? 'Save' : 'Turn on'}</button>
		{#if saved.home}<button onclick={() => put('home', 'Lights and plugs', null)}>Turn off</button>{/if}</div>
</section>

<section class="card day">
	<div class="row"><h2>Torrents</h2><span class="grow"></span><span class="badge" class:off={!saved.qbittorrent && !saved.transmission}>{badge('day:torrents', saved.qbittorrent || saved.transmission)}</span></div>
	<p class="muted">Progress and speed; a tap stops one or starts it again. Turn on the web interface in the app first: qBittorrent → Options → WebUI, or Transmission → Preferences → Remote.</p>
	{#each [['qbittorrent', 'qBittorrent', 'http://127.0.0.1:8080'], ['transmission', 'Transmission', 'http://127.0.0.1:9091']] as [id, name, at] (id)}
		<div class="row"><span class="name">{name}</span><input class="txt sm" bind:value={web[id].url} placeholder={at} /><input class="txt xs" bind:value={web[id].user} placeholder="name" autocomplete="off" /><input class="txt xs" type="password" bind:value={web[id].password} placeholder="password" autocomplete="off" />
			<button class="primary" onclick={() => saveWeb(id, name, true)}>Save</button>
			{#if saved[id]}<button onclick={() => saveWeb(id, name, false)}>Turn off</button>{/if}</div>
	{/each}
</section>

<section class="card day">
	<div class="row"><h2>Habits</h2><span class="grow"></span><span class="badge" class:off={!saved.habits}>{badge('day:habits', saved.habits)}</span></div>
	<p class="muted">One per line. Tick them off on the phone each day and watch the days in a row grow. For a focus timer, add Pomodoro from the gallery.</p>
	<div class="row"><textarea class="txt" rows="3" bind:value={f.habits} placeholder={'Read\nWalk'}></textarea><button class="primary" onclick={() => list('habits', 'Habits', f.habits)}>Save</button></div>
</section>

<section class="card day">
	<div class="row"><h2>Notes</h2><span class="grow"></span><span class="badge" class:off={!feeds['day:notes'] && !saved.notes}>{saved.notes ? 'on' : 'Obsidian: by itself'}</span></div>
	<p class="muted">The notes you changed last. Obsidian's vaults are found by themselves; add other folders of <code>.md</code> files here, one per line.</p>
	<div class="row"><textarea class="txt" rows="2" bind:value={f.notes} placeholder="/home/you/Notes"></textarea><button class="primary" onclick={() => list('notes', 'Notes', f.notes)}>Save</button></div>
</section>

<section class="card day">
	<div class="row"><h2>News and podcasts</h2><span class="grow"></span><span class="badge" class:off={!saved.news && !saved.podcasts}>{saved.news || saved.podcasts ? 'on' : 'off'}</span></div>
	<p class="muted">Addresses of RSS or Atom feeds, one per line. A tap opens the story or episode on this PC.</p>
	<div class="row chips">{#each NEWS as [name, url] (url)}<button onclick={() => (f.news = add(f.news, url))}>+ {name}</button>{/each}</div>
	<div class="row"><textarea class="txt" rows="3" bind:value={f.news} placeholder="News feeds"></textarea><button class="primary" onclick={() => list('news', 'News', f.news)}>Save</button></div>
	<div class="row"><textarea class="txt" rows="2" bind:value={f.podcasts} placeholder="Podcast feeds"></textarea><button class="primary" onclick={() => list('podcasts', 'Podcasts', f.podcasts)}>Save</button></div>
</section>

<section class="card day">
	<div class="row"><h2>Stocks and crypto</h2><span class="grow"></span><span class="badge" class:off={!saved.markets}>{badge('day:markets', saved.markets)}</span></div>
	<p class="muted">Symbols as on <a href="https://finance.yahoo.com" target="_blank" rel="noreferrer">Yahoo Finance</a>: <code>AAPL</code>, <code>RELIANCE.NS</code>, <code>BTC-USD</code>, <code>USDINR=X</code>.</p>
	<div class="row"><input class="txt" bind:value={f.markets} placeholder="AAPL, BTC-USD" /><button class="primary" onclick={() => list('markets', 'Stocks', f.markets)}>Save</button></div>
</section>

<section class="card day">
	<div class="row"><h2>Sports scores</h2><span class="grow"></span><span class="badge" class:off={!saved.sports}>{badge('day:sports', saved.sports)}</span></div>
	<p class="muted">Live scores and next matches. Add team names to see only theirs.</p>
	<div class="row chips">{#each LEAGUES as [name, id] (id)}<button onclick={() => (f.leagues = add(f.leagues, id))}>+ {name}</button>{/each}</div>
	<div class="row"><input class="txt" bind:value={f.leagues} placeholder="leagues" /><input class="txt sm" bind:value={f.teams} placeholder="teams (optional)" /><button class="primary" onclick={saveSports}>Save</button></div>
</section>

<section class="card day">
	<div class="row"><h2>Steam, editors, messages and downloads</h2><span class="grow"></span><span class="badge">nothing to set up</span></div>
	<p class="muted">Your installed Steam games and downloads, and the projects last opened in VS Code, Cursor, Windsurf or VSCodium, are in the phone's gallery when they're on this PC. So are Messages (what WhatsApp, Telegram, Slack, Teams, Signal and Discord on this PC said last), the newest files in your Downloads folder and in folders that OneDrive, Google Drive, Dropbox or Nextcloud keep on this PC, and your Spotify and Apple Music playlists once those are connected.</p>
</section>

<style>
	.day { margin-bottom: 16px; }
	.row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
	.grow { flex: 1; }
	.small { font-size: 12px; }
	.txt { font: inherit; padding: 9px 13px; border-radius: 14px; border: 0; box-shadow: inset 0 0 0 1px var(--line); background-color: var(--surface-low); color: var(--text); min-width: 260px; }
	.txt[type="password"] { width: auto; }
	.txt.sm[type="password"] { width: 220px; }
	.txt.xs[type="password"] { width: 130px; }
	.name { white-space: nowrap; }
	textarea.txt { resize: vertical; flex: 1; }
	.sm { min-width: 160px; }
	.xs { min-width: 80px; }
	.chips { flex-wrap: wrap; }
	.chips button { font-size: 12px; }
	.name { width: 96px; }
	.btn { padding: 10px 16px; border-radius: 99px; background: #fff; color: #000; text-decoration: none; font-weight: 600; font-size: 13.5px; }
	.ok { color: var(--ok); }
	.err { color: var(--danger, #ff453a); }
</style>
