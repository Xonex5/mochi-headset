# Headset battery

The battery of a USB headset that UPower doesn't see, read with
[headsetcontrol](https://github.com/Sapd/HeadsetControl), on Mochi's battery
card next to the mouse. Made for the Logitech PRO X Wireless, whose dongle
doesn't report its battery to the kernel.

## How it works

- The backend runs `headsetcontrol -b -o json` every 30 seconds and publishes
  each headset with a battery as `devices`, the same fields the battery
  module publishes for its devices. A headset that is off is left out. A
  reading that fails, from a timeout or a HID error, keeps the last level, up
  to two failures in a row. While `headsetcontrol` isn't installed, or finds
  no headset at all, it looks every 5 minutes instead, and says once in the
  journal that the program is missing.
- `qml/overrides/battery/Card.qml` replaces the battery module's card. It is
  the builtin `Card.qml` from Mochi 0.4.8, with the headsets from
  `Daemon.state("headset")` added after UPower's devices. A headset UPower
  already lists under the same name is not added twice.
- When the headset drops to `low` (15% by default), the island shows a notice
  once, like the battery module does for a mouse. It shows again only after
  the headset charges or climbs 5% above `low`.
  When UPower lists the same headset, the battery module sends that notice
  and the plugin stays quiet.

## Install

1. `headsetcontrol` must be installed and work without root
   (`headsetcontrol -b` prints the level).
2. List the plugin in `~/.config/mochi/plugins.toml`:

   ```toml
   [plugins.headset]
   source = "path:plugins/headset"
   ```

3. `mochi plugins install headset --yes` builds it.
4. Add `"headset"` to `modules`. The settings panel keeps its own copy of
   `modules` in `~/.config/mochi/changes.toml`, so add it there when that file
   has one. Then run `mochi reload`.

## Use

- `mochi ipc headset status` prints each headset's level.
- `mochi ipc headset refresh` reads the level now, and returns once the card
  and `status` have it.

Settings go in `[module.headset]`, see `settings.toml`.

## Mochi updates

The card override is a copy of the builtin `Card.qml`. After a Mochi update,
compare it with the new `modules/battery/qml/Card.qml` and carry the
headset lines (the `devices` property and its two uses) over if the builtin
changed. `Cargo.toml` builds against the SDK of Mochi 0.4.8
(`mochi-sdk`, tag `v0.4.8` of DavidutzDev/mochi): bump the tag to the
installed release, then run `cargo update -p mochi-sdk`, since the build
uses `--locked`.
