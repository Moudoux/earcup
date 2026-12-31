# earcup: design

A command-line tool for the settings of Sony WH-1000XM headphones, on Linux. Facts below are marked **source** (read in
someone's code), **measured** (seen on a WH-1000XM5, firmware 2.3.1, 2026-12-30) or **unknown**.

## 1. Rules

1. **No setting changes without being asked for.** Reading can't change any: `Query` has a private constructor that only
   takes GET commands, checked at compile time. Only `earcup set`, `earcup apply` and `earcup restore` send a `Change`.
2. **Never send the dangerous ones.** Factory reset is `f8 09 01`, the same command byte (`f8`) as Speak-to-Chat and
   pause when removed. So `Change` is built per setting from a closed list of table, command and subject (section 4),
   also checked at compile time, and the fake headset in the tests refuses everything else. There is never a "send these
   bytes" option. Factory reset and firmware update commands (`30`-`3f`) are out for good.
3. **Go by what the headset says,** not by its model: the function list decides what is asked, and general settings are
   found by name.
4. **Don't guess.** A value that isn't known is shown as bytes.
5. **Backups are complete or not made.**

## 2. Shape

One crate, a library and a thin binary; blocking I/O, no async, no D-Bus. Dependencies: anyhow, clap, libc, serde,
serde_json. One static binary (1.8 MB).

| File | What |
|---|---|
| `src/bluetooth.rs` | Kernel sockets: connected devices (HCI ioctl), the service's channel (SDP), the connection (RFCOMM). All the `unsafe` |
| `src/frame.rs` | Framing, escaping, checksum |
| `src/query.rs` | Every question that can be asked, and which function each needs |
| `src/change.rs` | Every message that changes a setting, and reading it back |
| `src/session.rs` | One message at a time, ACKs, sending again |
| `src/readout.rs` | Reads everything; keeps the raw replies |
| `src/settings.rs` | What the replies mean, as a struct (JSON) and as lines |
| `src/backup.rs` | Backup files, comparing |
| `src/restore.rs` | What to restore and what can't be; the order of several changes, and making them |
| `src/apply.rs` | Several changes asked for as JSON: checking them, and the report |
| `src/status.rs` | What `status --json` prints, with what can be chosen |
| `src/failure.rs` | The kinds of error, for `--json` |
| `src/functions.rs` | Names of the function numbers |

## 3. Protocol

Version 2, for the WH-1000XM5 and later. References: mos9527/SonyHeadphonesClient at `04fedec` (`libmdr/`, MIT), and
Gadgetbridge (AGPL, read only, no code taken).

**Connection.** RFCOMM, service UUID `956c7b26-d49a-4ba8-b03f-b17d393cb6e2`; channel 9 on the XM5 (measured) and XM6
(sonyctl). Version 1 headsets have `96cc203e-5068-46ad-b32d-e316f5e069ba` and another command set.

**Frame.** `3e`, type, sequence number, length (u32 big endian), payload, checksum (sum of all before it), `3c`. Between
the markers `3c`, `3d` and `3e` become `3d` and the byte with bit 4 cleared. Types: `01` ACK, `0c` table 1, `0e` table 2.

**Sequence.** 0 or 1. An ACK carries the other number, which is also the number of the sender's next message.

**Commands.** In groups of ten or so: GET n, RET n+1, SET n+2, NTFY n+3. The second byte is the subject and is repeated in
the reply. A question about something the headset doesn't have gets an ACK and no reply (measured).

**Start.** `00 00` gives the version and which tables exist, `04 01` the model, `04 02` the firmware, `06 00` (in each
table) the function list. No other handshake is needed (measured).

| Setting | GET | Reply | Value |
|---|---|---|---|
| Battery | `22 00` | `23 00 P C` | percent, 1 = charging |
| Codec | `12 02` | `13 02 V` | `10` LDAC, `01` SBC, `02` AAC |
| Noise control, XM5 | `66 17` | `67 17 X E M V L` | X 0 while a slider is dragged, 1 when done, E on, M 0 NC / 1 ambient, V voice, L level 1-20 |
| Noise control, XM6 | `66 19` | same, then `A S` | A automatic, S sensitivity (sonyctl's capture; mos9527) |
| Noise button | `66 30` | `67 30 V` | NC, ambient, off: 1 all, 2 NC and ambient, 3 NC and off, 4 ambient and off |
| Equaliser | `56 00` | `57 00 P N L...` | preset, count, levels from 0 |
| its range | `50 00 01` | `51 00 N S ...` | bands, steps (XM5: 6 and 21, so level 10 is 0), presets |
| its bands | `5a 00` | `5b 00 N (U HH)...` | U `01` Hz, `02` kHz, `10` Clear Bass |
| DSEE | `e6 01` | `e7 01 V` | 1 = on |
| Connection priority | `e6 00` | `e7 00 V` | 0 = sound quality |
| Speak-to-Chat | `f6 0c` | `f7 0c V _` | **0 = on** |
| its options | `fa 0c` | `fb 0c S T` | sensitivity, timeout |
| Pause when removed | `f6 01` | `f7 01 V` | **0 = on** |
| Auto power off | `26 05` | `27 05 V W` | `10` when taken off, `11` never; W is the time picked last |
| its options | `20 05` | `21 05 N V...` | XM5: `10` and `11`, no times |
| General settings | `d6 dN` | `d7 dN 00 V` | **0 = on**; the name comes from `d0 dN 01` |
| Voice guidance (table 2) | `46 01` | `47 01 V L` | **0 = on**, language |

**General settings differ per model.** On the XM5 `d1` is the touch panel and `d2` multipoint (measured, by name).
Gadgetbridge goes by number: its version 1 code uses `d2` for the touch panel, which here would switch multipoint, and
its version 2 code uses `d1` for wide area tap, which here is the touch panel.

**Equaliser presets.** Only the levels of the active preset can be read; there is no question for the others (source).
Presets on the XM5: Off, eight fixed ones (`10`-`17`), Manual (`a0`), Custom 1 and 2 (`a1`, `a2`).
A backup holds the active preset only; that is enough (decided 2026-12-30).
Sony's app shows the same preset, five bands and Clear Bass for Manual as earcup reads (measured, 2.3.1).

## 4. Changes

**The closed list** (agreed 2026-12-30). A message joins `is_allowed` in `src/change.rs` only when its step comes. Those
marked yes have been sent to an XM5 and stuck. Sources: mos9527 (`HeadphonesV2.cpp`), and Gadgetbridge
(`SonyProtocolImplV2.java`, its GitHub copy of December 2024).

| Setting | Message | Source | In the code |
|---|---|---|---|
| Ambient level | `68 17 01 E M V L`, the rest as read just before | both | yes |
| Noise control mode, focus on voice | the same; off is E 0 and M 0 | both | yes |
| Noise button | `68 30 V`, V 1 to 4 | mos9527; the values in both | yes |
| Equaliser preset | `58 00 P 00` | both | yes |
| Equaliser levels, of Manual and Custom only | `58 00 P N L...` | both | yes |
| DSEE | `e8 01 V` | both | yes |
| Speak-to-Chat, its options | `f8 0c V 01`, `fc 0c S T` | both | yes |
| Pause when removed | `f8 01 V` | both | yes |
| Touch panel | `d8 dN 00 V`, N found by name | mos9527; the layout in both | yes, but it changes the voice assistant too |
| Voice assistant, the phone's own only | `f8 04 30` | mos9527 | yes |
| Asking before a change, for the touch panel, voice assistant and multipoint | `94 00 00` | mos9527 | yes |
| Yes to a question: `0a` and `0c` for the touch panel, `07` for multipoint | `98 00 M 01` | mos9527 | yes, `0a` and `07`; `0c` wasn't asked |
| Multipoint | `d8 dN 00 V`, N found by name | mos9527; the layout in both | yes |
| Voice guidance (table 2) | `48 01 V` | both | yes |
| Connection priority | `e8 00 V`, V 0 or 1 | mos9527 | yes |
| Auto power off, `10` and `11` only | `28 05 V 00` | both; for times they disagree on the last value | yes |

**Never:** factory reset, firmware, power off, pairing, playback. **Left out:** quick access (values unknown) and voice
assistants other than the phone's own; a restore says that it skips them.

**How a change is made.** Read the setting, send it back with one value changed, wait for the ACK and up to 2 s for the
headset to announce it (command + 1, the same values), read again and compare every field. If it differs, that is an
error with both states in it. The XM5 sends the ACK, then the announcement (`69 17`, the same values as sent), and the
next read has the new value (measured, 20 to 5 and back in ambient sound mode). Nothing is sent if the value is already
right, or if the reply read before has an unknown value in it. Sending again after a lost ACK is safe, because a message
says what the setting is to be.

**Backups.** A change makes a backup only if there is none of this model. One before every change would make each of them
the newest, which is what `earcup diff` compares with. The old value is printed instead.

**The ambient level** is 1 to 20: mos9527's `kAmbientLevelRange` and Gadgetbridge's slider. Only for function `6b` (the
XM5's message); the XM6's (`6d`, `68 19`) waits for someone to try it.
It can only be set in ambient sound mode. With noise cancelling on, the XM5 acknowledges the message, but announces and
keeps the old level (measured, 20 to 19), so earcup refuses before sending anything.
The same goes for focus on voice: both apps offer it in ambient sound mode only (source; outside it not tried).

**Modes** (measured on the XM5, all three and back). The level reported with noise cancelling on is the one ambient sound
will have: set to 10 in ambient sound, it was still 10 with noise cancelling on and after switching back. So a restore of
another level while noise cancelling is on has to switch to ambient sound, set the level and switch back.

**The noise button** (measured on the XM5 with values 1 and 2; 3 and 4 are from source). With all three modes, a press goes
from noise cancelling to ambient sound, then off, then back.

**The equaliser** (measured on the XM5 with one band of Manual and with Bright, both and back). The headset only tells the
levels of the active preset. Custom 1 and 2 aren't in use and their levels needn't be kept (decided 2026-12-30).

- **Levels,** `58 00 P N L...`: `earcup set equaliser-levels BAND=LEVEL...`. All bands go together, so earcup sends back
  what was read just before with the wanted ones changed. N, the highest level and the order come from the capability and
  band replies (XM5: 6, and 0 to 20, Clear Bass first). Only Manual and Custom take levels, and only while active: a
  WF-LC900 that is sent levels with a fixed preset goes to Manual instead (source: mos9527,
  `docs/device-support/WF-LC900.md`). The XM5 acknowledges levels but doesn't announce them (measured, twice), so this
  takes the full 2 s before the setting is read again.
- **Choosing a preset,** `58 00 P 00`: `earcup set equaliser PRESET`. It leaves the stored levels alone: after Bright and
  back, Manual was the same as in the backup (measured). The XM5 announces it as `59 00 P N L...`, with the levels of that
  preset instead of the 0 that was sent, and reads back the same (measured; a WF-LC900 does too, in mos9527's
  `tests/WF-LC900-2.0.3-equalizer`). So this announcement is recognised by the preset's number only.
- **By name,** from the presets the capability reply lists. That matters: a WH-1000XM6 acknowledges the numbers of the
  XM5's presets and ignores them (source: mos9527, pull request 48). Reading back catches that too.

Bright is Clear Bass -1, then 0, +5, +7, +7, +9 (measured). The levels of the other fixed presets, and choosing them or
Custom, haven't been tried; their numbers are from both sources.

**DSEE** (measured on the XM5 with LDAC, off and back), `e8 01 V`, 1 = on and 0 = off: `earcup set dsee on|off`. Only
for function `e2`, as in mos9527. The XM5 announces it as `e9 01 V` right after the ACK, the same as in both sources, and
reads back the new value; no other setting changed. A headset can also say that DSEE can't be used right now: `e3 01 S`,
asked with `e2 01`, and `e5 01 S` unasked, 0 = usable (source, and mos9527's recordings of a WF-LC900, which does that in
its listening modes). earcup doesn't ask; reading back is what counts.

**Speak-to-Chat** (measured on the XM5: on, sensitivity low, timeout long, each and back), for function `fc`:
`earcup set speak-to-chat on|off`, `speak-to-chat-sensitivity` and `speak-to-chat-timeout`. The XM5 announces all of it
(`f9 0c V 01`, `fd 0c S T`, the same values as sent) and reads back the same.

- **The switch,** `f8 0c V 01`, **0 = on**. The last value is a preview mode, which both sources send as off (1), and the
  XM5 reports as off. It shares `f8` with the factory reset, so only the pair `f8 0c` is on the list.
- **The options,** `fc 0c S T`, go together: S 0 auto, 1 high, 2 low; T 0 short, 1 standard, 2 long, 3 never. earcup sends
  back what was read just before with one changed. mos9527's app offers them only while Speak-to-Chat is on, but
  the XM5 takes and keeps them while it's off too (measured), so a restore needn't switch it on. The values not named
  above are from both sources.

**Pause when removed** (measured on the XM5, off and back), `f8 01 V`, **0 = on**, for function `f1`: `earcup set
pause-when-removed on|off`. Another one that shares `f8` with the factory reset; only the pair `f8 01` is on the list.
The XM5 announces it as `f9 01 V` and reads back the same. Auto power off when taken off doesn't change with it.

**Touch panel** (measured on the XM5, off and back, with a side effect: see below), `d8 dN 00 V`, **0 = on**:
`earcup set touch-panel on|off`. The 0 before the value is the type, a switch. earcup asks for the names (`d0 dN 01`) and
takes the number called `TOUCH_PANEL_SETTING`. All of `d8 d1` to `d8 d4` are on the list, but nothing else than that name
is looked for. Sent on its own, the XM5 refuses to switch it off: it acknowledges `d8 d1 00 01`, announces the old value
(`d9 d1 00 00`) and keeps it (measured). It wants to ask first, see Alerts.

**Alerts.** A headset with function `90` (the XM5 has it) can hold a change back and ask first.

- **Turning them on:** `94 00 00`, which mos9527 sends on every connection. Without it, a LinkBuds S takes a change of its
  assignable controls, repeats the old value and keeps it (source: mos9527, issue 74), which is what the XM5 does here.
  That report gives the message as `94 01 00`; mos9527's code for this protocol version has 0 for the type.
- **The question:** `99 00 M T`. M is the message: `0a` for switching the touch panel off, `0b` the same with a
  reconnection, `0c` and `0d` for on, `06` and `07` for multipoint. T is 1 if it wants a yes or no.
- **The answer:** `98 00 M A`, A 1 = yes, 0 = no. The change is held until then: a WF-LC900 does so when multipoint is
  switched off, because that drops all its connections (source: mos9527, pull request 64).

Measured on the XM5: after `94 00 00` (an ACK, no announcement), `d8 d1 00 01` gets the question `99 00 0a 01` instead of
the old value, and without an answer the touch panel stays on. earcup sends `94 00 00` only right before it changes the
touch panel, the voice assistant or multipoint. For the touch panel it says yes to `0a` when it was asked to switch it
off, and to `0c` when on, and for multipoint to `07`: typing the command is the agreement. Any other question gets no
answer and is an error.
Measured: after `98 00 0a 01` it announces `d9 d1 00 01` and the touch panel is off. Switching it on makes no question,
only `d9 d1 00 00`. Whether `94 00 00` lasts longer than the connection isn't known.

**The touch panel takes the voice assistant with it** (measured on the XM5). Switching the panel off also sets the voice
assistant to none: `f9 04 ff` right after the announcement, and `f7 04 ff` from then on. Switching the panel on doesn't
bring it back (it was `30`, the phone's own). That is probably what the question warns of. `earcup set touch-panel` says so
on stderr, and doesn't put it back by itself, because it can't know what it was.

**Voice assistant,** `f8 04 V`, for function `f4`: `earcup set voice-assistant phone`, which only sends `30`, the phone's
own. Measured on the XM5, from none, with the touch panel on and after `94 00 00`: no question, `f9 04 30`, and it reads
back the same. Not tried without `94 00 00`, nor with the touch panel off. The other values aren't on the list.

**Connection priority** (measured on the XM5, to stable connection and back), `e8 00 V`, 0 = sound quality, 1 = stable
connection: `earcup set connection-priority sound-quality|stable-connection`. The third value, 2, is a low latency beta
(source) and isn't sent. Only for function `e1`: headsets with `e3` or `e7` have a message of their own, which mos9527
prefers. The XM5 announces it as `e9 00 V` and reads back the same, and no other setting changes.

- **It changes the codec under a running connection.** With LDAC in use, the XM5 went to AAC and refused LDAC: BlueZ logged
  a rejected `SET_CONFIGURATION`, and PipeWire couldn't switch and fell back to the call profile (mSBC). In the 15 s or so
  before it was undone, PipeWire didn't find its way back to a music codec; whether it would have isn't known.
- **It also resets the settings connection.** Two of the four connections in that time ended with "connection reset by
  peer". The change itself was read back before that.
- **Back to sound quality** brought LDAC back on both sides within 15 s, without reconnecting.
- **No question came,** without `94 00 00`. mos9527 lists several that fit: `00`, `76` and `77` (it disconnects), `1c` (sound
  quality first) and `71` (sound quality with two devices connected). earcup answers none of them; one that comes is an
  error.

**Auto power off** (measured on the XM5, to never and back), `28 05 V W`, `10` = when taken off, `11` = never, for
function `25`: `earcup set auto-power-off when-taken-off|never`. The XM5 asks nothing, announces it as `29 05 V W` and
reads back the same; no other setting changes. That the headphones really stay on wasn't tried.

- **Only what the headset offers.** earcup asks for the options first (`20 05`, not in backups). The XM5 has `10` and `11`
  (measured), the same as a LinkBuds S, which takes the numbers of times but goes back to `10` (source: mos9527, issue 74).
- **W** is the time picked last (source: mos9527 calls it `lastSelectPowerOffElements`). Both sources send 0 with `10` and
  `11`. With times mos9527 still sends 0, and Gadgetbridge the time again, so times aren't on the list. If W is read as
  anything but 0, earcup refuses, because a change would lose it.

**Voice guidance** (measured on the XM5, off and back), `48 01 V` in table 2, **0 = on**, for function `41` or `42` of that
table: `earcup set voice-guidance on|off`. It is the only change in table 2, and the list has the table in it: `48 01` in
table 1 doesn't compile. The XM5 asks nothing, announces it as `49 01 V`, without the language, and reads back `47 01 V L`.
The language stays the same and so do all other settings; earcup compares the language too. mos9527 also describes a longer
message with the language at the end, but doesn't send it, and neither does Gadgetbridge. An announcement with the language
after it, which mos9527 describes too, is recognised as well. Tried without `94 00 00` only, which it doesn't need.

**Multipoint** (measured on the XM5, off and back on), `d8 dN 00 V`, **0 = on**, the number found by the name
`MULTIPOINT_SETTING` (`d2` on the XM5): `earcup set multipoint on|off`. earcup sends `94 00 00` first. The XM5 then asks
`99 00 07 01` both ways: it will drop all its connections. Without an answer (tried for off) it stays as it was, and so
does the connection. After `98 00 07 01` it announces `d9 d2 00 V`, hangs up within a second, and comes back by itself.

- **Only `07` gets a yes** (agreed 2026-12-30), and only for multipoint. `06`, the same with LDAC being disabled, gets no
  answer and is an error. Each `Change` carries the question it agrees to, so a yes can't go to another setting.
- **Reading it back.** After the yes a lost connection is no error. earcup waits up to 60 s for the same address to be
  connected, opens a new connection and reads until the setting has the new value. It only connects when the kernel lists
  the headset: BlueZ 5.88 reconnects by itself after a timeout or a suspend, but not when the headset hangs up (source:
  `disconnect_cb` in `plugins/policy.c`), so it is the headset that comes back.
- **It was quick:** read back over the new connection 4 s after the yes for off, and 3 s for on. LDAC came back both times,
  and no other setting changed. With a second device connected it hasn't been tried.

**Restoring** (agreed 2026-12-30; measured on the XM5, all settings away and back): `earcup restore [FILE] [--yes]`, by default the newest
backup. It has no messages of its own, only those above.

1. The model has to match. Another firmware version is only mentioned.
2. It shows what differs, what it skips and why, and whether the sound or the connection is interrupted, and asks once.
   Without a terminal it needs `--yes`. That yes also covers the questions `0a`, `0c` and `07`, and no others.
3. It saves what the headset has now in `before-restore`, a folder next to the backups, so that the newest backup, which
   `earcup diff` and the next restore use, stays the same.
4. It writes only what differs, reading each one back, in this order:
   - Those that don't depend on others: noise button, DSEE, Speak-to-Chat and its options, pause when removed, auto power
     off, voice guidance.
   - The equaliser: the preset, then its levels, which can only be set while it's active.
   - Noise control. If the level or focus on voice differs: ambient sound first, then those, then the mode of the backup,
     also if setting them failed.
   - The touch panel, then the voice assistant, which switching the panel off sets to none.
   - The connection priority, which can reset the connection, then a new connection.
   - Multipoint, which always drops it.
5. It reads everything again and compares. Exit code 0 is the same, 1 is any difference left, skipped ones too, 2 an error.

- **Skipped:** quick access, voice assistants other than the phone's own, the language of voice guidance, times for auto
  power off, and values earcup doesn't know. General settings are compared by name.
- **When one fails** the others go on, over a new connection, because the headset may still wait for an answer. If the
  connection is lost when it shouldn't be, it stops and lists what wasn't tried. This is only tried with the fake headset.
- **Measured:** 12 settings to other values in 12 s, and 13 back in 13 s, the voice assistant being the one more. All were
  read back. The only questions were `0a` for the touch panel off and `07` for multipoint both ways. Multipoint works over
  the new connection right after the connection priority. LDAC was back a second after the second restore.
- The first new connection after the drop can fail: it did in one of the two runs, 3 s after the yes, and the next attempt a
  second later worked (measured). That is what trying again is for.
- Focus on voice and the level stay as set after switching from ambient sound to off (measured). Manual had kept its levels
  while Bright was on, so going back needed only the preset.

## 5. Steps

1. **Reading and backups** (0.1). Done, except trying it on an XM6.
2. **Changing settings**, as in section 4. Done on the XM5: the noise control mode, ambient level, focus on
   voice, noise button, equaliser, DSEE, Speak-to-Chat, pause when removed, touch panel, the phone's own voice
   assistant, voice guidance, connection priority, auto power off and multipoint.
3. **Restore** from a backup, as in section 4. Done on the XM5.
4. **KDE:** a page in System Settings, as in section 7. It reads, applies changes, backs up and
   restores, all tried on the XM5, and has an Arch package.

## 6. Open questions

- Firmware 2.5.1 is out; everything measured here is from 2.3.1. After an update: compare with the backup, record the
  replies again, and try each change again. It can't be undone. Its notes have a security update without details; whether
  that fixes WhisperPair (CVE-2025-36911), which the XM5 is on the researchers' list for, isn't known.
- Whether the ambient level can be changed while noise control is off (unknown; refused for now).
- Multipoint on other models. From source: a WF-LC900 asks `07` for off, as the XM5 does (mos9527, pull request 64). On a
  LinkBuds S no write stuck, not even with alerts on (mos9527, issue 74), though its reply to `d0 d2` has the same summary
  as the XM5's, `MULTIPOINT_SETTING_SUMMARY_LDAC_AVAILABLE`. Gadgetbridge (Codeberg, December 2026) always sends
  `98 00 06 01` after the change without waiting for a question, and uses `d8 d1`, which on the XM5 is the touch panel.
- Switching multipoint while a second device is connected (not tried).
- Whether the computer gets back to a music codec by itself after a change to stable connection (undone after about 15 s).
- How two apps get along: what happens when Sony's app is connected at the same time (unknown).
- Whether the levels can be read right after the ACK, without waiting 2 s for an announcement that doesn't come (not
  tried).
- Quick access (`f7 0d 02 A B`) is double and triple tap, but the values aren't known.
- XM6: `e7` (connection mode with LE Audio), listening modes, head gestures and the call settings aren't read yet.

## 7. KDE

A page of its own in System Settings (a KCM) where every setting that earcup can change can be changed, with KDE's Apply
and Reset buttons (decided 2026-12-30). It's in `kde/`.

**What KDE offers** (source: Plasma 6.8.4 and KCMUtils 6.33 as installed on 2026-12-30).

- A page is a C++ plugin with a QML interface: a class derived from `KQuickConfigModule`, built with
  `kcmutils_add_qml_kcm`, which takes the QML from a folder `ui` and installs to `plasma/kcms/systemsettings`.
- `KAbstractConfigModule` has `load()`, `save()` and `defaults()` to override, `setNeedsSave` for the Apply button, and
  `setButtons` with `Help`, `Default` and `Apply`.
- KDE's Bluetooth page can't be extended: BlueDevil's `src/kcm` loads no plugins and has no place for them. The page can be
  in the same category (`X-KDE-System-Settings-Parent-Category: hardware`). BlueDevil is GPL: read it, don't copy it.
- `kcmshell6 NAME` opens one page by itself. NAME can also be the path of the built plugin, which needs no installing:
  it tries its argument as a file first (source: `src/kcmshell/main.cpp`). `--smoke-test` closes it again, with exit code 1
  if it couldn't be loaded.
- **Apply** calls `save()` and then `setNeedsSave(false)` at once, whatever `save()` is still doing (source:
  `src/kcmoduleqml.cpp`). **Reset** calls `load()`, and so does opening the page. **OK**, in `kcmshell6`, saves and closes in
  the same moment (source: `src/kcmultidialog.cpp`).
- **Leaving with changes,** by closing the window or choosing another page, makes System Settings ask whether to apply or
  discard them, which are `save()` and `load()` (source: `app/ModuleView.cpp`, `resolveChanges`).
- **Instant apply:** `supportsInstantApply` is true unless a module says otherwise, since KCMUtils 6.16. Nothing in System
  Settings 6.8.4 or KCMUtils 6.33 looks at it yet (source), but the page sets it to false, because some changes drop the
  connection. That is why it needs 6.16.
- The module belongs to the window, and is destroyed with it, not when another page is chosen.

**Shape.** The page knows nothing about the protocol. It runs the `earcup` program and reads its JSON, so the closed lists,
reading back and the questions stay in one place.

- **C++:** as little as possible. It runs `earcup`, holds what was read and what the user changed, and says whether there is
  something to apply.
- **QML:** Kirigami forms. What the headset doesn't have isn't shown.
- **No daemon.** It reads when it opens, after applying, and with a refresh button.
- **Never wait in the interface.** Reading takes about a second, applying up to a minute if the headset has to come back. So
  `earcup` runs in the background, and the page is disabled and shows that it's busy. Closing the window halfway must not
  stop `earcup` halfway:
  - `QProcess` kills its child in its destructor, unless its state is `NotRunning`, which a class derived from it can set
    itself (source: Qt 6.12.1, `qprocess.cpp`). Tried with a shell script: it got its input and finished after its parent
    was gone. The input has to be written before `save()` returns, because of OK. While reading, killing it is fine.
  - KDE starts programs as systemd services with `ExitType=cgroup`, so that one that is closed doesn't take its children
    along (source: KIO 6.33, `systemdprocessrunner.cpp`).
  - `earcup` itself aborted when it had something to say on stderr and nobody read it any more, because `eprintln!` panics
    then (measured). It uses `note!` now, and there is a test for it. The page sends stderr to `/dev/null`.

**What earcup needed first** (agreed and built 2026-12-30). Names and values are those of `settings` in `status --json`,
everywhere: what is read can be sent back as it is.

1. **What can be chosen:** `status --json` also has `device` (the address, to pass back with `--device`), `unanswered`, and
   `options`, in the shape of `settings`, with a list of values or a range (`min`, `max`) for each. What isn't in `options`
   can't be changed: another message (the XM6's noise control), or a value earcup doesn't know. It goes by the same strict
   reading as the changes. `equalizer.presets_with_levels` are those whose levels can be set. One more question is asked for
   it, `20 05` (measured: 0.74 s instead of 0.71 s). `kde/tests/status.json` is an example, and a test keeps it true.
2. **Several changes at once:** `earcup apply`, with only what should change as JSON on stdin. The steps, their order, going
   on after a failure and waiting for the headset are those of `src/restore.rs`, and it adds no messages. Measured on the
   XM5: DSEE off, ambient sound and level 12 took 2.0 s with the readings before and after, in three messages.
   - Everything is checked before anything is sent: unknown names and values, `null`, a level of a band that isn't there or
     of a fixed preset, and the voice assistant while the touch panel is off or goes off. The value it has now can always
     be asked for, and is no change.
   - The ambient level and focus on voice are refused unless the mode is, or becomes, ambient sound.
   - It doesn't ask: running it is the agreement, as with `set`, for the questions `0a`, `0c` and `07` only. It makes a
     backup first if there is none.
   - It prints `backup` (the file, if it made one), `applied`, `failed`, `not_tried`, and `status`, all of
     `status --json` read again at the end, or `null` if that failed. Speak-to-Chat can be in there twice, because its
     switch and its options are two messages.
   - Exit code 0: all is done. 1: something failed or wasn't tried, or the last reading failed. 2: nothing was changed.
3. **What a restore would change:** `earcup restore [FILE] --dry-run`, with `drops_connections` and `changes_codec` in the
   JSON, and when the backup was made (`created`, UTC) and with which `firmware`. Exits with 1 if something differs, as
   `diff` does. `kde/tests/restore.json` is an example, and a test keeps it true.
4. **Errors as JSON:** with `--json`, every error is also printed on stdout as `error`, with a `kind` and a `message`. Mistakes
   on the command line itself are text only.

| Kind | Where | What |
|---|---|---|
| `not_connected` | the command | No headphones that earcup can talk to |
| `several_connected` | the command | `devices` has the addresses |
| `unsupported` | the command | The older protocol, or no settings service |
| `connection_lost` | the command | Connecting failed, or they stopped answering |
| `invalid` | the command | A mistake in what `apply` was given; nothing was sent |
| `no_backup` | the command | None of this model |
| `other` | the command | Anything else |
| `not_sent` | one change | It failed before the message was sent |
| `not_kept` | one change | It was read back as something else |
| `question` | one change | The headset asked something that earcup doesn't say yes to |
| `unsure` | one change | It may or may not have been made |

`set` changes one thing, so with it the last three can be the kind of the whole command. A setting that takes several
messages (noise control, the equaliser) can be `not_sent` after its first message was; `status` has what it is now.

**The page.**

| Part | What |
|---|---|
| Top | Model, firmware, battery, codec |
| Noise control | Mode; level and focus on voice, which only count in ambient sound mode; what the button does |
| Equaliser | Preset; sliders, which only work for Manual and Custom |
| Sound | DSEE, connection priority |
| Speak-to-Chat | On or off, sensitivity, timeout |
| Controls | Touch panel, voice assistant (the phone's own only), voice guidance |
| Other | Pause when removed, auto power off, multipoint |
| Title bar | Refresh; back up; restore, with the list of differences first |

- **Apply** writes only what the user changed, not all that is shown. **Reset** goes back to what was read. No Defaults
  button: Sony's defaults aren't known, and a factory reset is out.
- **Warnings before applying:** multipoint drops all Bluetooth connections, the connection priority changes the codec and
  interrupts the sound, and the touch panel sets the voice assistant to none. Pressing Apply after that is the agreement
  that typing the command is in the terminal, for the questions `0a`, `0c` and `07` only.
- **The level and focus on voice** are disabled unless ambient sound is picked on the page, like in Sony's app (decided
  2026-12-30). Going through ambient sound, as a restore does, would be heard, for a value that has no effect yet.
- **The sliders of Manual and Custom** work only once that preset is active, so after Apply, because the headset only tells
  the levels of the active one.
- **States to show:** no headphones, several (`--device`), busy, a change that failed, and `earcup` not installed.

**Applying** (built 2026-12-31). `kde/earcup.cpp` runs the program and holds the changes, `kde/module.cpp` is the module,
`kde/ui/main.qml` the page. Tested with a fake `earcup`, and tried by hand on the XM5 with `just kde-run`: DSEE, the noise
control mode and the ambient level with Apply, and DSEE with OK, which closes the window at once. `earcup diff` found no
difference from the backup after putting them back. The other settings, and failures, were only tested with the fake one.

- `save()` writes only what was changed as JSON to `earcup apply --json --device ADDRESS`, with the address of the reading
  that is shown. The input is written and closed before `save()` returns: `waitForBytesWritten` does it without the event
  loop. The process is left running if the page goes. The tests close the page right after `save()` and halfway, and fail
  if either part is taken out.
- `needsSave` is true while something is changed, the settings are read and nothing is running. So it's false after
  `save()`, as KDE sets it too, and true again when the answer is there and something failed.
- `load()` reads the first time, and after that only drops what was changed, because Reset goes back to what was read.
  Refresh reads again, and keeps what was changed.
- The answer's `status` replaces what is shown. If there is none, also because `earcup` failed as a whole, it reads again.
- **What stays changed** is what failed or wasn't tried, unless the new reading says that it is that way now. It also stays
  while the headphones are gone, and is dropped if others come in their place.
- **What depends on what** is in `dropImpossibleChanges`: another mode than ambient sound drops a changed level and focus on
  voice, another preset drops changed levels, and the touch panel off drops a changed voice assistant.
- The warning about the voice assistant isn't shown if that is none already.

**Backup and restore** (built 2026-12-31). Tested with a fake `earcup`, and tried by hand on the XM5 with `just kde-run`: a
backup, DSEE off, and restoring it. The new backup was the same as an older one of the same settings, the file in
`before-restore` differed from it in DSEE only, and `earcup diff` found no difference afterwards. Restoring other settings
from the page, and failures, were only tested with the fake one.

- **Back Up** runs `earcup backup --json`, and says where the file is. It saves what the headphones have, not what was
  changed on the page and isn't applied yet.
- **Restore…** runs `earcup restore --dry-run --json`, which takes the newest backup, and shows the answer in a dialog: when
  it was made, what changes, what differs but can't be restored, and whether the connection or the sound is interrupted.
  Settings and values are in earcup's words, as in the terminal. **Other File…** compares another one, and starts in the
  folder of the backups, where `before-restore` is too.
- **Restore** in the dialog is the agreement, and runs `earcup restore --yes --json FILE`, with the file that was compared:
  the newest may be another one by then. After it the page reads everything again.
- Restoring drops what was changed on the page and isn't applied, and the dialog says so. Otherwise the page wouldn't show
  what was restored.
- Backing up and restoring go on when the page is closed, like applying. The tests fail if that is taken out.
- `earcup` removes a backup that it couldn't finish, on a full disk for instance. Before, it stayed, and every later `set`,
  `apply` and `restore` failed on it. Tried with a limit on the file size.

**Packaging** (built 2026-12-31). A second Arch package, `earcup-kcm` in `dist/arch-kde`, that depends on `earcup`, so that
the command stays one static binary without Qt. It runs the page's tests while building. For now both are installed from the
repo with `makepkg -si`, not through system-config (decided 2026-12-31). CI runs on Ubuntu 24.04, which has no Plasma 6, so
the page is built and tested in an Arch container (tried in Docker, not on GitHub yet).

**Steps:** the changes to earcup, with the fake headset (done); a mock-up (done, approved 2026-12-30); a page that only reads (done); applying
(done); backup and restore (done); packaging (done).
Later, perhaps, a switch for noise control in the system tray, with the same commands.
