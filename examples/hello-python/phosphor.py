"""A tiny SDK for Phosphor external plugins (standard library only).

    from phosphor import Plugin
    p = Plugin()

    @p.press("greet")
    def greet(ev):
        return {"toast": f"Hello {ev.settings.get('name', 'world')}"}

    p.run()

Handlers get an Event with .key, .action, .settings, .size, .value and .device.
A press handler may return a reply dict: {"toast": ..., "navigate": ..., "openUrl": ...},
or raise an exception, which shows as an error on the deck.
"""
import json
import sys
import threading
import traceback


class Event:
    def __init__(self, msg):
        self.raw = msg
        self.action = msg.get("action")
        self.key = msg.get("key")
        self.settings = msg.get("settings") or {}
        self.size = tuple(msg.get("size") or (1, 1))
        self.value = msg.get("value")
        self.device = msg.get("device")


class Plugin:
    def __init__(self):
        self.settings = {}
        self.plugin_id = None
        self.data_dir = None
        self._out = threading.Lock()
        self._press, self._value, self._mount, self._unmount, self._suggest = {}, {}, {}, {}, {}
        self._on_settings = []
        self.mounted = {}  # key id -> Event, for live keys on screen

    # ── registering handlers ──
    def _reg(self, table, action):
        def deco(fn):
            table[action] = fn
            return fn
        return deco

    def press(self, action): return self._reg(self._press, action)
    def value(self, action): return self._reg(self._value, action)        # faders: ev.value is 0–100
    def mount(self, action): return self._reg(self._mount, action)        # a live key appeared
    def unmount(self, action): return self._reg(self._unmount, action)    # …and went away
    def suggest(self, action): return self._reg(self._suggest, action)    # fn(field, settings) -> [{value, label}]

    def on_settings(self, fn):
        self._on_settings.append(fn)
        return fn

    # ── talking to Phosphor ──
    def send(self, msg):
        with self._out:
            sys.stdout.write(json.dumps(msg) + "\n")
            sys.stdout.flush()

    def set(self, key, **state):
        """Change how a key looks, e.g. set(key, big="6", sub="D6", view="text"). None removes a field."""
        self.send({"type": "set", "key": key, "state": state})

    def notify(self, message, level="info"):
        self.send({"type": "notify", "message": message, "level": level})

    def log(self, message, level="info"):
        self.send({"type": "log", "message": message, "level": level})

    # ── main loop ──
    def _reply(self, msg, table):
        ev = Event(msg)
        reply = {"type": "done", "id": msg.get("id")}
        fn = table.get(ev.action)
        try:
            out = fn(ev) if fn else None
            if isinstance(out, dict):
                reply.update(out)
        except Exception as e:  # noqa: BLE001 — shown on the deck
            traceback.print_exc()
            reply["error"] = str(e) or type(e).__name__
        self.send(reply)

    def _handle(self, msg):
        t = msg.get("type")
        if t == "start":
            self.settings = msg.get("settings") or {}
            self.plugin_id, self.data_dir = msg.get("plugin"), msg.get("dataDir")
        elif t == "settings":
            self.settings = msg.get("settings") or {}
            for fn in self._on_settings:
                fn(self.settings)
        elif t == "press":
            self._reply(msg, self._press)
        elif t == "value":
            self._reply(msg, self._value)
        elif t == "mount":
            ev = Event(msg)
            self.mounted[ev.key] = ev
            if ev.action in self._mount:
                self._mount[ev.action](ev)
        elif t == "unmount":
            ev = self.mounted.pop(msg.get("key"), None)
            if ev and ev.action in self._unmount:
                self._unmount[ev.action](ev)
        elif t == "suggest":
            fn = self._suggest.get(msg.get("action"))
            opts = fn(msg.get("field"), msg.get("settings") or {}) if fn else []
            self.send({"type": "options", "id": msg.get("id"), "options": opts})

    def run(self):
        for line in sys.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                self._handle(json.loads(line))
            except Exception:  # keep running; the traceback goes to Phosphor's log
                traceback.print_exc()
