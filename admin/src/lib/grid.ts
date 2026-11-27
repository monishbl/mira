// Same placement rules as the phone (mobile/lib/grid.dart): moving or
// resizing onto other tiles pushes them to the nearest free spots.
export type Box = { id: string; x: number; y: number; w: number; h: number };

const overlaps = (a: Box, x: number, y: number, w: number, h: number) =>
	a.x < x + w && x < a.x + a.w && a.y < y + h && y < a.y + a.h;

export function freeSpot(tiles: Box[], w: number, h: number, cols: number, rows: number, near?: [number, number]) {
	let best: [number, number] | null = null;
	let bestD = Infinity;
	for (let y = 0; y + h <= rows; y++)
		for (let x = 0; x + w <= cols; x++) {
			if (tiles.some((t) => overlaps(t, x, y, w, h))) continue;
			if (!near) return [x, y] as [number, number];
			const d = Math.abs(x - near[0]) + Math.abs(y - near[1]);
			if (d < bestD) [bestD, best] = [d, [x, y]];
		}
	return best;
}

export function placeTile(
	tiles: Box[], id: string, x: number, y: number, w: number, h: number, cols: number, rows: number
): Box[] | null {
	if (w < 1 || h < 1 || x < 0 || y < 0 || x + w > cols || y + h > rows) return null;
	const next = tiles.map((t) => ({ ...t }));
	const moved = next.find((t) => t.id === id)!;
	Object.assign(moved, { x, y, w, h });
	const settled: Box[] = [moved];
	const displaced: Box[] = [];
	for (const t of next) {
		if (t === moved) continue;
		(overlaps(t, x, y, w, h) ? displaced : settled).push(t);
	}
	for (const t of displaced) {
		const spot = freeSpot(settled, t.w, t.h, cols, rows, [t.x, t.y]);
		if (!spot) return null;
		[t.x, t.y] = spot;
		settled.push(t);
	}
	return next;
}
