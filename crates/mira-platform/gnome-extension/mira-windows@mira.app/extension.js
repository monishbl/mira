// Mira window bridge: GNOME Shell keeps the window list to itself, so this
// exports a small D-Bus object (on the Shell's own connection, bus name
// org.gnome.Shell, path /io/mira/Shell) that the Mira daemon reads.
// Windows() and Workspaces() return JSON; Changed is emitted (at most every
// 150 ms) when windows open, close, are retitled, focused, minimized or
// moved, and when workspaces change. PressNotification() does what a click on
// a notification (or one of its buttons) does, DismissNotification() what its
// close button does (GNOME lets only the app itself do either). Nothing runs while nothing changes.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';

const IFACE = `<node>
  <interface name="io.mira.Shell">
    <method name="Version"><arg type="u" direction="out"/></method>
    <method name="Windows"><arg type="s" direction="out"/></method>
    <method name="Workspaces"><arg type="s" direction="out"/></method>
    <method name="Op">
      <arg type="s" name="id" direction="in"/>
      <arg type="s" name="op" direction="in"/>
      <arg type="s" name="arg" direction="in"/>
      <arg type="b" direction="out"/>
    </method>
    <method name="SwitchWorkspace"><arg type="i" name="index" direction="in"/><arg type="b" direction="out"/></method>
    <method name="PressNotification">
      <arg type="u" name="id" direction="in"/>
      <arg type="i" name="button" direction="in"/>
      <arg type="s" name="label" direction="in"/>
      <arg type="b" direction="out"/>
    </method>
    <method name="DismissNotification"><arg type="u" name="id" direction="in"/><arg type="b" direction="out"/></method>
    <signal name="Changed"/>
  </interface>
</node>`;

function listed(w) {
    return w.get_window_type() === Meta.WindowType.NORMAL && !w.is_skip_taskbar();
}

function isMaximized(w) {
    if (typeof w.is_maximized === 'function')
        return w.is_maximized();
    return w.get_maximized() === Meta.MaximizeFlags.BOTH;
}

function setMaximized(w, on) {
    if (typeof w.is_maximized === 'function') {
        if (on) w.maximize(); else w.unmaximize();
    } else if (on) {
        w.maximize(Meta.MaximizeFlags.BOTH);
    } else {
        w.unmaximize(Meta.MaximizeFlags.BOTH);
    }
}

class Bridge {
    constructor() {
        this._signals = [];
        this._windowSignals = new Map();
        this._pending = 0;
        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE, this);
        this._dbus.export(Gio.DBus.session, '/io/mira/Shell');

        const display = global.display;
        const wm = global.workspace_manager;
        this._connect(display, 'window-created', (_d, w) => { this._follow(w); this._changed(); });
        this._connect(display, 'notify::focus-window', () => this._changed());
        this._connect(wm, 'active-workspace-changed', () => this._changed());
        this._connect(wm, 'workspace-added', () => this._changed());
        this._connect(wm, 'workspace-removed', () => this._changed());
        for (const a of global.get_window_actors())
            this._follow(a.meta_window);
    }

    _connect(obj, sig, fn) {
        this._signals.push([obj, obj.connect(sig, fn)]);
    }

    _follow(w) {
        if (!w || this._windowSignals.has(w))
            return;
        const ids = ['notify::title', 'notify::minimized', 'workspace-changed', 'position-changed', 'size-changed']
            .map(s => w.connect(s, () => this._changed()));
        ids.push(w.connect('unmanaged', () => {
            for (const id of this._windowSignals.get(w) ?? [])
                w.disconnect(id);
            this._windowSignals.delete(w);
            this._changed();
        }));
        this._windowSignals.set(w, ids);
    }

    // Bursts (a drag emits many position changes) become one signal.
    _changed() {
        if (this._pending)
            return;
        this._pending = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 150, () => {
            this._pending = 0;
            this._dbus.emit_signal('Changed', null);
            return GLib.SOURCE_REMOVE;
        });
    }

    _windows() {
        return global.get_window_actors().map(a => a.meta_window).filter(w => w && listed(w));
    }

    _find(id) {
        return this._windows().find(w => String(w.get_id()) === id) ?? null;
    }

    Version() {
        return 2;
    }

    Windows() {
        const focus = global.display.get_focus_window();
        return JSON.stringify(this._windows().map(w => {
            const r = w.get_frame_rect();
            const ws = w.get_workspace();
            return {
                id: String(w.get_id()),
                app: String(w.get_wm_class() ?? w.get_gtk_application_id() ?? ''),
                title: String(w.get_title() ?? ''),
                pid: w.get_pid(),
                minimized: w.minimized,
                focused: w === focus,
                maximized: isMaximized(w),
                fullscreen: w.is_fullscreen(),
                workspace: w.is_on_all_workspaces() || !ws ? -1 : ws.index(),
                monitor: w.get_monitor(),
                x: r.x, y: r.y, w: r.width, h: r.height,
            };
        }));
    }

    Workspaces() {
        const wm = global.workspace_manager;
        const active = wm.get_active_workspace_index();
        const out = [];
        for (let i = 0; i < wm.get_n_workspaces(); i++) {
            const ws = wm.get_workspace_by_index(i);
            out.push({index: i, active: i === active, windows: ws.list_windows().filter(listed).length});
        }
        return JSON.stringify(out);
    }

    Op(id, op, arg) {
        const w = this._find(id);
        if (!w)
            return false;
        const now = global.get_current_time();
        switch (op) {
        case 'focus':
            Main.activateWindow(w, now);
            return true;
        case 'close':
            w.delete(now);
            return true;
        case 'minimize':
            w.minimize();
            return true;
        case 'maximize':
            setMaximized(w, !isMaximized(w));
            return true;
        case 'fullscreen':
            if (w.is_fullscreen()) w.unmake_fullscreen(); else w.make_fullscreen();
            return true;
        case 'place': {
            const f = arg.split(',').map(Number);
            if (f.length !== 4 || f.some(n => !Number.isFinite(n)))
                return false;
            const [fx, fy, fw, fh] = f.map(n => Math.min(1, Math.max(0, n)));
            if (w.is_fullscreen()) w.unmake_fullscreen();
            setMaximized(w, false);
            const a = w.get_work_area_current_monitor();
            w.move_resize_frame(true,
                Math.round(a.x + fx * a.width), Math.round(a.y + fy * a.height),
                Math.max(50, Math.round(fw * a.width)), Math.max(50, Math.round(fh * a.height)));
            Main.activateWindow(w, now);
            return true;
        }
        case 'space': {
            const i = parseInt(arg, 10);
            if (!(i >= 0 && i < global.workspace_manager.get_n_workspaces()))
                return false;
            w.change_workspace_by_index(i, false);
            return true;
        }
        }
        return false;
    }

    SwitchWorkspace(index) {
        const wm = global.workspace_manager;
        if (index < 0 || index >= wm.get_n_workspaces())
            return false;
        wm.get_workspace_by_index(index).activate(global.get_current_time());
        return true;
    }

    _notification(id) {
        return Main.notificationDaemon?._fdoNotificationDaemon?._notifications?.get(id);
    }

    DismissNotification(id) {
        const n = this._notification(id);
        n?.destroy(MessageTray.NotificationDestroyedReason.DISMISSED);
        return !!n;
    }

    // `button`: its place, with the label it must have; -1: the notification.
    PressNotification(id, button, label) {
        const n = this._notification(id);
        if (!n)
            return false;
        if (button < 0) {
            n.activate();
            return true;
        }
        const action = n.actions?.[button];
        if (!action || action.label !== label)
            return false;
        action.activate();
        return true;
    }

    destroy() {
        if (this._pending)
            GLib.source_remove(this._pending);
        for (const [obj, id] of this._signals)
            obj.disconnect(id);
        for (const [w, ids] of this._windowSignals)
            for (const id of ids)
                w.disconnect(id);
        this._windowSignals.clear();
        this._dbus.unexport();
    }
}

export default class MiraWindows extends Extension {
    enable() {
        this._bridge = new Bridge();
    }

    disable() {
        this._bridge?.destroy();
        this._bridge = null;
    }
}
