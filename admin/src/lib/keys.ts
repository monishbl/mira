// Browser keyboard event -> Mira key combo ("ctrl+shift+t").
const CODE: Record<string, string> = {
	Minus: 'minus', Equal: 'equal', BracketLeft: '[', BracketRight: ']', Backslash: 'backslash',
	Semicolon: 'semicolon', Quote: 'apostrophe', Backquote: 'grave', Comma: 'comma', Period: 'period',
	Slash: 'slash', Space: 'space', Enter: 'enter', NumpadEnter: 'enter', Tab: 'tab', Escape: 'esc',
	Backspace: 'backspace', Delete: 'delete', Insert: 'insert', Home: 'home', End: 'end',
	PageUp: 'pageup', PageDown: 'pagedown', ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up',
	ArrowDown: 'down', CapsLock: 'capslock', PrintScreen: 'printscreen', ScrollLock: 'scrolllock',
	Pause: 'pause', ContextMenu: 'menu', AudioVolumeMute: 'volumemute', AudioVolumeDown: 'volumedown',
	AudioVolumeUp: 'volumeup', MediaTrackNext: 'medianext', MediaTrackPrevious: 'mediaprev',
	MediaStop: 'mediastop', MediaPlayPause: 'mediaplaypause'
};
const MODS = ['Control', 'Shift', 'Alt', 'Meta', 'OS'];

/** null while only modifiers are held. */
export function comboFromEvent(e: KeyboardEvent): string | null {
	if (MODS.includes(e.key)) return null;
	let key: string | undefined;
	if (/^Key[A-Z]$/.test(e.code)) key = e.code.slice(3).toLowerCase();
	else if (/^Digit[0-9]$/.test(e.code)) key = e.code.slice(5);
	else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(e.code)) key = e.code.toLowerCase();
	else key = CODE[e.code];
	if (!key) return null;
	const parts = [];
	if (e.ctrlKey) parts.push('ctrl');
	if (e.altKey) parts.push('alt');
	if (e.shiftKey) parts.push('shift');
	if (e.metaKey) parts.push('super');
	parts.push(key);
	return parts.join('+');
}
