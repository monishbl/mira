// The gallery's categories, as on the phone (mobile/lib/picker_gallery.dart)
// and the PC (catalog.rs BUILT_IN): Mira's own widgets, then apps.
import type { CatalogItem } from './api.js';
import { glyph } from './icons.js';

export const BUILT_IN = ['Media', 'Audio', 'System', 'Info', 'Time', 'Desktop', 'Power & focus', 'Input', 'Tools', 'Phone media', 'Notes', 'Custom'];
const APP_ORDER = ['Discord', 'Meetings', 'OBS', 'Streams', 'Home Assistant', 'Radio', 'AI', 'Dev', 'Games'];

export const isApp = (c: string) => !BUILT_IN.includes(c);

export const categoryLabel = (c: string) =>
	({ Info: 'Weather', 'Phone media': 'Phone', Streams: 'Twitch & YouTube', Dev: 'Developer', AI: 'AI agents' })[c] ?? c;

export const categoryIcon = (c: string) =>
	glyph(({
		Media: 'music_note', Audio: 'volume_up', System: 'memory', Info: 'wb_sunny', Time: 'timer', Desktop: 'desktop_windows',
		'Power & focus': 'bolt', Input: 'keyboard', Tools: 'handyman', 'Phone media': 'smartphone', Notes: 'checklist', Custom: 'tune',
		Discord: 'headset_mic', Meetings: 'video_call', OBS: 'videocam', Streams: 'live_tv', 'Home Assistant': 'home', Radio: 'radio',
		AI: 'auto_awesome', Dev: 'code', Games: 'sports_esports'
	} as Record<string, string>)[c] ?? 'extension');

/** Categories present in [items], one section, in rail order. */
export function categories(items: CatalogItem[], apps: boolean): string[] {
	const present = new Set(items.map((i) => i.category));
	if (!apps) return BUILT_IN.filter((c) => present.has(c));
	const others = [...present].filter((c) => isApp(c) && !APP_ORDER.includes(c)).sort();
	return [...APP_ORDER.filter((c) => present.has(c)), ...others];
}

const kindOf = (i: CatalogItem) => (typeof i.tile.kind === 'string' ? i.tile.kind : Object.keys(i.tile.kind)[0]);

/** One control per tile (a button or toggle), else a panel or widget. */
export const isSingle = (i: CatalogItem) => (kindOf(i) === 'Button' || kindOf(i) === 'Toggle') && i.w * i.h <= 2;
