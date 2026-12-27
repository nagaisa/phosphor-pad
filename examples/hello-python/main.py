"""Hello Python: an example Phosphor plugin. See phosphor.py and docs/PLUGINS.md."""
import random
import threading
import time

from phosphor import Plugin

p = Plugin()


@p.press("greet")
def greet(ev):
    return {"toast": f"{p.settings.get('greeting', 'Hello')}, {ev.settings.get('name') or 'world'}!"}


# ── dice: a live key that shows its last roll ──
@p.mount("dice")
def dice_shown(ev):
    p.set(ev.key, view="text", big="?", sub=f"D{ev.settings.get('sides', '6')}")


@p.press("dice")
def roll(ev):
    sides = int(ev.settings.get("sides") or 6)
    n = random.randint(1, sides)
    p.set(ev.key, view="text", big=str(n), sub=f"D{sides}", active=(n == sides))
    if n == sides:
        return {"toast": {"message": f"Natural {n}!", "level": "success"}}
    return None


# ── ticker: counts seconds while the key is on screen ──
started = {}


@p.mount("ticker")
def ticker_shown(ev):
    started[ev.key] = time.time()


@p.unmount("ticker")
def ticker_gone(ev):
    started.pop(ev.key, None)


@p.press("ticker")
def ticker_reset(ev):
    started[ev.key] = time.time()


def tick():
    while True:
        for key, t0 in list(started.items()):
            s = int(time.time() - t0)
            p.set(key, view="text", big=f"{s // 60}:{s % 60:02d}", sub="UPTIME")
        time.sleep(1)


threading.Thread(target=tick, daemon=True).start()
p.run()
