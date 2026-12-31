<div align="center">

<img src="dist/earcup.svg" width="180" alt="earcup: headphones with one sound running through both ear cups">

# earcup

**Your Sony headphones' settings, from the Linux command line.**

Noise control, equaliser, battery and the rest, without the phone app.

![Linux](https://img.shields.io/badge/Linux-BlueZ-0c7f8f?style=for-the-badge&logo=linux&logoColor=white)
![Sony WH-1000XM5](https://img.shields.io/badge/Sony-WH--1000XM5-14969f?style=for-the-badge&logo=sony&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-2024-1d7fc4?style=for-the-badge&logo=rust&logoColor=white)
[![MIT licence](https://img.shields.io/badge/licence-MIT-1d5fc4?style=for-the-badge)](LICENSE)

[Usage](#usage) •
[Headphones](#headphones) •
[Backups](#backups) •
[Installing](#installing) •
[How it works](#how-it-works) •
[Design](docs/PLAN.md)

</div>

---

earcup asks the headphones for their settings over Bluetooth and prints them. It can save them to a file and tell you
later what changed.

It can also change the noise control (the mode, the ambient sound level, focus on voice and what the button does), the
equaliser (the preset, and the levels of Manual and Custom), DSEE, the connection priority, Speak-to-Chat, pausing when
you take them off, auto power off, the touch panel, multipoint, voice guidance and, in part, the voice assistant. The
other settings are read-only.

```console
$ earcup
WH-1000XM5 (firmware 2.3.1)

Battery              73%
Codec                LDAC
Noise control        noise cancelling (ambient level 20)
Noise button         noise cancelling, ambient sound
Equaliser            Manual
  Clear Bass         +10
  400 Hz             +10
  1000 Hz            +7
  2500 Hz            0
  6300 Hz            +3
  16000 Hz           +6
DSEE                 on
Connection priority  sound quality
Speak-to-Chat        off
  Options            sensitivity auto, timeout standard
Touch panel          on
Multipoint           on
Pause when removed   on
Auto power off       when taken off
Voice assistant      the phone's own
Voice guidance       on
```

## Usage

Pair and connect the headphones as usual, then:

| Command | What it does |
|---|---|
| `earcup` or `earcup status` | Shows the settings, the battery level and the codec |
| `earcup backup [FILE]` | Saves the settings to a new file |
| `earcup diff [FILE]` | Compares the settings with a backup, by default the newest |
| `earcup restore [FILE]` | Puts the settings back as they are in a backup, by default the newest. Shows what differs and asks first; `--yes` doesn't ask, and `--dry-run` only shows it |
| `earcup apply` | Changes several settings at once, given as JSON: see [Scripts](#scripts) |
| `earcup set noise-control MODE` | Switches to `cancelling`, `ambient` or `off` |
| `earcup set ambient-level LEVEL` | Changes the ambient sound level, 1 to 20. Only in ambient sound mode |
| `earcup set noise-button MODE MODE [MODE]` | Picks the modes the headphones' button goes through, such as `cancelling ambient` |
| `earcup set focus-on-voice on\|off` | Lets voices through more. Only in ambient sound mode |
| `earcup set equaliser PRESET` | Chooses a preset, such as `bright`, `bass-boost`, `manual` or `off` |
| `earcup set equaliser-levels BAND=LEVEL...` | Changes levels, such as `400=3 clear-bass=-2`. Only while Manual or a Custom preset is on |
| `earcup set dsee on\|off` | Switches DSEE, Sony's upscaling of compressed music |
| `earcup set connection-priority PRIORITY` | Puts `sound-quality` or `stable-connection` first. This changes the codec and interrupts the sound. Where it was tried, `stable-connection` left the computer in call quality until it was undone |
| `earcup set speak-to-chat on\|off` | Switches Speak-to-Chat, which pauses the music when you start talking |
| `earcup set speak-to-chat-sensitivity LEVEL` | How easily it takes a sound for your voice: `auto`, `high` or `low` |
| `earcup set speak-to-chat-timeout TIME` | How long after you stop talking the music comes back: `short`, `standard`, `long` or `never` |
| `earcup set pause-when-removed on\|off` | Pauses the music when you take the headphones off |
| `earcup set auto-power-off WHEN` | Switches the headphones off `when-taken-off`, or `never` |
| `earcup set touch-panel on\|off` | Switches the touch controls on the ear cup. Switching them off also sets the voice assistant to none, and switching them on doesn't bring it back |
| `earcup set multipoint on\|off` | Lets the headphones stay connected to two devices at once. They drop all their Bluetooth connections to change it; earcup waits for them to come back and checks |
| `earcup set voice-assistant phone` | Makes the headphones start the phone's own voice assistant |
| `earcup set voice-guidance on\|off` | Switches the spoken messages |
| `earcup features` | Lists the functions the headphones say they have |

| Option | What it does |
|---|---|
| `--json` | Prints JSON, errors too, for [scripts](#scripts) and widgets |
| `--device ADDRESS` | Picks one, when several headphones are connected |
| `--trace` | Prints every message to and from the headphones on stderr |

It needs no root, no daemon and no configuration. `earcup diff` exits with 0 if nothing changed and 1 if something did;
`earcup restore` with 0 if all is as in the backup afterwards and 1 if something still differs. Errors exit with 2.

### Scripts

`earcup status --json` prints the `settings`, and in `options` what each can be set to. A setting that isn't in `options`
can't be changed. `earcup apply` takes the same names and values on stdin, with only what should change:

```sh
echo '{"dsee": true, "noise_control": {"mode": "ambient sound", "ambient_level": 12}}' | earcup apply --json
```

It checks everything before the first change, makes the changes in an order that works, and reads each one back. It
doesn't ask, also not for multipoint, which drops all Bluetooth connections. With `--json` it prints what was `applied`,
what `failed` and why, what was `not_tried` because the connection was lost, and the `status` afterwards. It exits with 0
if all was done, 1 if something wasn't, and 2 if nothing was changed.

With `--json`, an error is printed as `{"error": {"kind": "not_connected", "message": "..."}}`. The kinds are in
[docs/PLAN.md](docs/PLAN.md#7-kde).

## Headphones

| Model | |
|---|---|
| WH-1000XM5 | Works (tested with firmware 2.3.1) |
| WH-1000XM6 | Should mostly work, but nobody has tried it |
| WH-1000XM4 and older | Don't work: they speak an older protocol |

earcup goes by the functions the headphones say they have, not by their model, so other recent Sony headphones may work
too. Values it doesn't understand are shown as bytes. If you try another model, the output of
`earcup features` and `earcup --trace` is what's needed to support it.

## Backups

`earcup backup` writes a JSON file to `~/.local/state/earcup/backups`, or wherever you say. It holds the settings in
readable form, and the headphones' own replies, which are what a restore uses. It never replaces a file, and it
makes no backup at all if the headphones leave a question unanswered.

What a backup doesn't have:

- **The equaliser presets you aren't using.** The headphones only tell the levels of the preset that is on. To save
  Custom 1 as well, switch to it with `earcup set equaliser custom-1` and run `earcup backup custom-1.json`, then the same
  for Custom 2. Name the file: in the usual folder it would become the newest backup, which `earcup diff` compares with.
- Function settings earcup doesn't read yet, such as the list of paired devices.

`earcup restore` compares the headphones with a backup, shows what differs, asks, and changes only that. It first saves
what they have now in `before-restore`, next to the backups, so a restore can be undone with `earcup restore FILE`. It
can't restore quick access, voice assistants other than the phone's own or the language of voice guidance, and says so if
they differ. Restoring multipoint drops all Bluetooth connections of the headphones for a few seconds.

## Installing

On Arch Linux, build the package from [dist/arch/PKGBUILD](dist/arch/PKGBUILD):

```sh
git clone https://github.com/Moudoux/earcup
cd earcup/dist/arch
makepkg -si
```

For the page in KDE's System Settings, under **Headphones**, then build the package from
[dist/arch-kde/PKGBUILD](dist/arch-kde/PKGBUILD), which needs the first one:

```sh
cd ../arch-kde
makepkg -si
```

Anywhere else, `cargo build --release` makes one static binary in `target/x86_64-unknown-linux-gnu/release/`.

## How it works

- **Finding the headphones.** The kernel lists the connected Bluetooth devices. earcup asks each one whether it offers
  Sony's settings service, and on which RFCOMM channel.
- **Asking.** Messages are a command, a subject and a value, in a small frame with a checksum. Each one is acknowledged,
  and sent again if it got lost. The whole read-out takes under a second and doesn't interrupt the music.
- **Asking can't change anything.** Questions are only made in [src/query.rs](src/query.rs), and making one from a command
  that isn't on the list of questions doesn't compile.
- **Changing.** The messages that change a setting are a short closed list in [src/change.rs](src/change.rs). Anything
  else, such as a factory reset or a firmware update, doesn't compile either. earcup makes a backup first if there is
  none, reads the setting again after the change, and says so if it didn't stick.

The protocol notes and the design are in [docs/PLAN.md](docs/PLAN.md).

## Development

Uses [just](https://github.com/casey/just). `just check` runs what CI runs: rustfmt, clippy, the tests and `cargo audit`.
`just kde-test` builds and tests
the page for KDE's System Settings in [kde/](kde/), and `just kde-run` opens it without installing it.
The tests need no headphones: they talk to a fake one that gives the recorded answers of a real WH-1000XM5 and fails the
test if it's sent anything but a question or a listed change.

## Credits

The protocol was worked out by others. earcup's knowledge of it comes from
[SonyHeadphonesClient](https://github.com/mos9527/SonyHeadphonesClient) by mos9527, Amr Satrio and contributors, a full
graphical client for many platforms, and from the WH-1000XM6 notes of [sonyctl](https://github.com/sevsev9/sonyctl) by
Severin Mairinger. Their licences are in [THIRD-PARTY.md](THIRD-PARTY.md).

## Licence

MIT, see [LICENSE](LICENSE).

earcup is a personal project. It isn't affiliated with or endorsed by Sony.
