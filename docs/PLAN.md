# earcup: design

A command-line tool for the settings of Sony WH-1000XM headphones, on Linux. Facts below are marked **source** (read in
someone's code), **measured** (seen on a WH-1000XM5, firmware 2.3.1, 2026-12-30) or **unknown**.

## 1. Rules

1. **No setting changes without being asked for.** Version 0.1 can't change any: `Query` has a private constructor that
   only takes GET commands, checked at compile time, and the fake headset in the tests refuses everything else.
2. **Never send the dangerous ones.** Factory reset is `f8 09 01`, the same command byte (`f8`) as Speak-to-Chat and
   pause when removed. So when writing comes, messages are built per setting from a closed list. There is never a "send
   these bytes" option. Firmware update commands (`30`-`3f`) are out for good.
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
| `src/query.rs` | Every message that can be sent, and which function each needs |
| `src/session.rs` | One question at a time, ACKs, sending again |
| `src/readout.rs` | Reads everything; keeps the raw replies |
| `src/settings.rs` | What the replies mean, as a struct (JSON) and as lines |
| `src/backup.rs` | Backup files, comparing |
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
| Noise control, XM5 | `66 17` | `67 17 X E M V L` | X changing, E on, M 0 NC / 1 ambient, V voice, L level 0-20 |
| Noise control, XM6 | `66 19` | same, then `A S` | A automatic, S sensitivity (sonyctl's capture; mos9527) |
| Noise button | `66 30` | `67 30 V` | which modes it goes through |
| Equaliser | `56 00` | `57 00 P N L...` | preset, count, levels from 0 |
| its range | `50 00 01` | `51 00 N S ...` | bands, steps (XM5: 6 and 21, so level 10 is 0), presets |
| its bands | `5a 00` | `5b 00 N (U HH)...` | U `01` Hz, `02` kHz, `10` Clear Bass |
| DSEE | `e6 01` | `e7 01 V` | 1 = on |
| Connection priority | `e6 00` | `e7 00 V` | 0 = sound quality |
| Speak-to-Chat | `f6 0c` | `f7 0c V _` | **0 = on** |
| its options | `fa 0c` | `fb 0c S T` | sensitivity, timeout |
| Pause when removed | `f6 01` | `f7 01 V` | **0 = on** |
| Auto power off | `26 05` | `27 05 V W` | `10` when taken off, `11` never |
| General settings | `d6 dN` | `d7 dN 00 V` | **0 = on**; the name comes from `d0 dN 01` |
| Voice guidance (table 2) | `46 01` | `47 01 V L` | **0 = on**, language |

**General settings differ per model.** On the XM5 `d1` is the touch panel and `d2` multipoint (measured, by name).
Gadgetbridge always uses `d2` for the touch panel, which here would switch multipoint.

**Equaliser presets.** Only the levels of the active preset can be read; there is no question for the others (source).
Presets on the XM5: Off, eight fixed ones (`10`-`17`), Manual (`a0`), Custom 1 and 2 (`a1`, `a2`).

## 4. Steps

1. **Reading and backups** (0.1). Done, except trying it on an XM6.
2. **Changing settings.** Per setting: take a backup if there is none newer than the last change, send, wait for the
   reply, read again, compare, and say so if it didn't stick. Start with one that is easy to hear and undo (the ambient
   level). Then noise control, the equaliser, the switches, power off.
3. **Restore** from a backup: show the differences, ask, then write only those.
4. **All equaliser presets in a backup:** switch to each preset, read, switch back. Needs writing, and is audible.
5. **KDE.** Not designed. Likely a Plasma widget that runs `earcup --json`. A daemon only if it has to follow changes
   live (the headset does send notifications while connected).

## 5. Open questions

- How two apps get along: what happens when Sony's app is connected at the same time (unknown).
- `f8 0c` for Speak-to-Chat: Gadgetbridge sends `f8 0c V 01`, mos9527 the same (1 = no preview).
- Whether choosing a preset with zero levels (`58 00 P 00`) leaves its stored levels alone (source says so by usage;
  unmeasured).
- Quick access (`f7 0d 02 A B`) is double and triple tap, but the values aren't known.
- XM6: `e7` (connection mode with LE Audio), listening modes, head gestures and the call settings aren't read yet.
