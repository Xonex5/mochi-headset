# Headset

The battery of a USB headset that UPower doesn't see, on Mochi's battery card
next to the mouse, and a control center page for its sidetone (hearing your
own voice) and automatic power-off. Both go through
[headsetcontrol](https://github.com/Sapd/HeadsetControl). Made for the Logitech PRO X Wireless, whose dongle
doesn't report its battery to the kernel.

## The battery

- The backend runs `headsetcontrol -b -o json` every 30 seconds and publishes
  each headset with a battery as `devices`, the same fields the battery
  module publishes for its devices. A headset that is off is left out. A
  reading that fails, from a timeout or a HID error, keeps the last level, up
  to two failures in a row. While `headsetcontrol` isn't installed, or finds
  no headset at all, it looks every 5 minutes instead, and says once in the
  journal that the program is missing.
- `views/overrides/battery/Card.json` replaces the battery module's card. It
  draws what the builtin card of Mochi 0.5.0 draws, with the headsets added
  after UPower's devices. A headset UPower already lists under the same name
  is not added twice. The backend picks the lines and publishes them as
  `lines`.
- Without a mouse or another device in UPower, on a computer without a
  battery, Mochi hides the battery card, and the plugin can't stop it. The
  headset then has a card of its own in the control center. A battery widget
  on the desktop stays hidden.
- When the headset drops to `low` (15% by default), the island shows a notice
  once, like the battery module does for a mouse. It shows again only after
  the headset charges or climbs 5% above `low`.
  When UPower lists the same headset, the battery module sends that notice
  and the plugin stays quiet.

## The settings

The Headset page shows what `headsetcontrol` says the headset can do:
sidetone, automatic power-off, lights and voice prompts. It is there only
while a headset with one of them is on.

- Most headsets can't say what their values are, the PRO X among them. The
  page shows the last value set through Mochi that worked, kept for each
  headset in `~/.local/state/mochi/headset.json`, and "Not set" before that.
  A value changed with another program doesn't show.
- The headset gets the sidetone when you let go of the slider. If it fails,
  the page says why and goes back to the last value that worked.
- `headsetcontrol` runs once at a time, for a setting or a battery reading.
  Of several values that wait for the same control, only the newest is sent.
- Whether a headset keeps its settings when it turns off depends on the
  model. In `headsetcontrol`'s source, many SteelSeries headsets get a save
  command, the Corsair Virtuoso XT was seen keeping them, and the ASTRO A50
  Gen 4 loses them with its base station's power. The Logitech G733 turns its
  lights back on
  ([issue 123](https://github.com/Sapd/HeadsetControl/issues/123)). Nothing
  says what the PRO X does. So the plugin sets the values you picked again
  when a headset comes back on, and when Mochi starts. `reapply = false`
  turns that off. It never sends a value you didn't pick.
- On the PRO X, you hear the sidetone only while an app uses the microphone
  ([issue 526](https://github.com/Sapd/HeadsetControl/issues/526)).

The equalizer isn't here because `headsetcontrol` doesn't list the presets or
their names in its output. Chatmix isn't either: it can only be read.

### Limits

- The plugin learns that a headset is on from the battery reading, every
  `interval` seconds. A headset turned off and on between two readings
  doesn't get its values again. With no headset plugged in, it looks every 5
  minutes. `mochi ipc headset refresh` looks at once.
- `headsetcontrol` picks a headset by its USB vendor and product, so two of
  the same model can't be told apart: only the first one is set.
- A headset without a battery reading counts as on while it's plugged in.

## Install

The plugin needs Mochi 0.5.0 or newer. The last version for Mochi 0.4.8 is
commit `935f32d`.

1. `headsetcontrol` must be installed and work without root
   (`headsetcontrol -b` prints the level).
2. List the plugin in `~/.config/mochi/plugins.toml`:

   ```toml
   [plugins.headset]
   source = "git:github.com/Xonex5/mochi-headset"
   ```

3. `mochi plugins install headset --yes` builds it.
4. Add `"headset"` to `modules`. The settings panel keeps its own copy of
   `modules` in `~/.config/mochi/changes.toml`, so add it there when that file
   has one. Then run `mochi reload`.

## Use

- `mochi ipc headset status` prints each headset's level.
- `mochi ipc headset refresh` reads the level now, and returns once the card
  and `status` have it.
- `mochi ipc headset sidetone 40` sets the sidetone, from 0 (off) to 128.
- `mochi ipc headset auto-off 30` turns the headset off after 30 minutes
  unused, up to 90. 0 is never.
- `mochi ipc headset lights on` and `mochi ipc headset voice-prompts off`,
  for a headset that has them.

Without a value, these four print the last one set. With several headsets on,
add which one, by id or a part of its name:
`mochi ipc headset sidetone 40 046d:0aba`.

Settings go in `[module.headset]`, see `settings.toml`.

## Tests

`cargo test` runs the backend with `tests/fake-headsetcontrol` in place of the
real program, so it never touches a headset.

## Mochi updates

The card override follows the builtin card, `modules/battery/ui/src/card.rs`
in Mochi. After a Mochi update, compare it with the new one: what it draws is
in `views/overrides/battery/Card.json` and `views/Lines.json`, and which lines
it lists in `src/card.rs`. `Cargo.toml` builds against the SDK of Mochi 0.5.0
(`mochi-sdk`, tag `v0.5.0` of DavidutzDev/mochi): bump the tag to the
installed release, then run `cargo update -p mochi-sdk`, since the build
uses `--locked`.
