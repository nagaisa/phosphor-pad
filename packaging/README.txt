Phosphor @VERSION@ for Linux (x86_64)
https://github.com/nagaisa/phosphor-pad

Start it:
  ./install-deps.sh --tools   the small tools some keys use (sound, hotkeys). Asks first
  ./run.sh                    starts Phosphor. Then open http://localhost:7430

Stop it with Ctrl+C. To see the PIN for other devices: ./run.sh --pin
To start it at login: Settings > Device > Start Phosphor when you log in.

Update it: stop Phosphor, delete this folder and unpack the new one in its place.
Your deck and settings are in ~/.local/share/phosphor and stay as they are.

Remove it: turn off starting at login, then delete this folder and ~/.local/share/phosphor.

Phosphor is MIT licensed (LICENSE). What it's made with: THIRD_PARTY_NOTICES.md and
THIRD_PARTY_LICENSES.txt.
