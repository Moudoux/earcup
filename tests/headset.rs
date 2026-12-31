//! Runs earcup against a fake headset that answers with recorded replies. The fake speaks the
//! real framing, and fails the test when it gets anything but a known GET or, if the test
//! allows changes, one of the changes agreed in `docs/PLAN.md`.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use earcup::apply::{Request, report};
use earcup::backup::{Backup, differences, ensure, latest};
use earcup::change::{
    Changed, ChatOption, ChatOptions, Multipoint, NoiseSetting, multipoint, set_auto_power_off,
    set_chat_option, set_connection_priority, set_dsee, set_levels, set_multipoint,
    set_noise_button, set_noise_control, set_pause_when_removed, set_phone_assistant, set_preset,
    set_speak_to_chat, set_touch_panel, set_voice_guidance,
};
use earcup::failure::{Kind, kind, kind_of_change};
use earcup::frame::{ACK, Decoder, Frame};
use earcup::readout::{Bytes, Functions, Readout, Replies, identify, read};
use earcup::restore::{Patience, Plan, Restored, restore};
use earcup::session::{Link, Session};
use earcup::settings::{
    Equalizer, NoiseButton, NoiseControl, NoiseMode, PowerOff, Preset, Priority, Sensitivity,
    Settings, Timeout, rows,
};
use earcup::status::Status;
use serde_json::{Value, json};

const XM5: &str = include_str!("data/wh-1000xm5-2.3.1.txt");

/// Even command numbers ask or set; these are the ones that ask (see `ProtocolV2T1.hpp`).
const GETS: [u8; 18] = [
    0x00, 0x04, 0x06, 0x12, 0x20, 0x22, 0x26, 0x46, 0x50, 0x56, 0x5a, 0x66, 0xd0, 0xd6, 0xe6, 0xf6,
    0xfa, 0x02,
];

const NOISE_GET: [u8; 2] = [0x66, 0x17];
const EQ_GET: [u8; 2] = [0x56, 0x00];
/// In table 2.
const GUIDANCE_GET: [u8; 2] = [0x46, 0x01];

#[derive(Default)]
struct FakeHeadset {
    /// Frame type, query, reply.
    replies: Vec<(u8, Vec<u8>, Vec<u8>)>,
    decoder: Decoder,
    /// The sequence number the next query must have.
    expected: u8,
    seq: u8,
    outbox: VecDeque<u8>,
    /// Queries left to lose, as if the radio dropped them.
    lose: usize,
    /// Send something unasked before each reply, as when a button is pressed.
    chatty: bool,
    /// What to do with a change; without this it fails the test.
    changes: Option<OnChange>,
    changed: Vec<Vec<u8>>,
    /// The count and levels of the equaliser presets that were active before.
    levels: BTreeMap<u8, Vec<u8>>,
    /// The question asked, and the change that waits for the answer.
    held: Option<(u8, Vec<u8>)>,
    /// Whether this connection said that the headset can ask questions.
    alerts: bool,
    /// Only multipoint may be switched, and not the touch panel, which is otherwise the only one.
    multipoint: bool,
    /// Acknowledge changes with this command and subject, and do nothing.
    refuse: Option<[u8; 2]>,
    /// Close the connection at the change with this command and subject, and stay away.
    leave_at: Option<[u8; 2]>,
    gone: bool,
    /// The headset closed the connection.
    closed: bool,
    acks: usize,
    sent: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum OnChange {
    Make,
    /// Make it, but don't announce it.
    MakeSilently,
    /// Acknowledge it and do nothing.
    Ignore,
    /// Ask about the touch panel first, and make the change on a yes.
    Ask,
    /// Ask whether it may reconnect, which gets no answer.
    AskToReconnect,
    /// Ask this about any change, which gets no answer.
    AskThis(u8),
    /// What a WH-1000XM5 does with every setting: ask before it switches the touch panel off, and
    /// ask and hang up for multipoint. Both may be switched.
    AsMeasured,
    /// Ask whether it may drop its connections, and on a yes make the change and do that.
    AskAndDrop(Hangup),
    /// Make it, and switch the mode too, as if the button was pressed meanwhile.
    MakeAndSwitchMode,
    /// Make it, but voice guidance comes back in another language.
    MakeInAnotherLanguage,
    /// Lose it once.
    LoseThenMake,
    /// Lose this and everything after it, but not the message that allows questions.
    GoSilent,
}

/// How far it gets before the connection is gone. Not measured, so all of them are tried.
#[derive(Clone, Copy, PartialEq)]
enum Hangup {
    BeforeTheAck,
    AfterTheAck,
    AfterAnnouncing,
}

fn unhex(text: &str) -> Vec<u8> {
    let bytes = text.split_whitespace();
    bytes.map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

impl FakeHeadset {
    fn new(recording: &str) -> Self {
        let lines = recording.lines().filter(|l| !l.starts_with('#'));
        let replies = lines.map(|line| {
            let [kind, query, reply] = line.split('|').collect::<Vec<_>>()[..] else {
                panic!("bad line: {line}");
            };
            (unhex(kind)[0], unhex(query), unhex(reply))
        });
        Self {
            replies: replies.collect(),
            ..Self::default()
        }
    }

    /// Replaces the reply to a query, or takes it away.
    fn with(mut self, query: &[u8], reply: Option<&[u8]>) -> Self {
        let i = self.replies.iter().position(|(_, q, _)| q == query);
        let i = i.expect("a recorded query");
        match reply {
            Some(reply) => self.replies[i].2 = reply.to_vec(),
            None => drop(self.replies.remove(i)),
        }
        self
    }

    fn post(&mut self, kind: u8, seq: u8, payload: &[u8]) {
        let payload = payload.to_vec();
        self.outbox.extend(Frame { kind, seq, payload }.encode());
    }

    fn make(&mut self, table: u8, change: &[u8]) {
        self.changed.push(change.to_vec());
        if change == [0x94, 0x00, 0] {
            self.alerts = true;
            return;
        }
        if let [0x98, 0x00, message, 1] = *change {
            let (asked, held) = self.held.take().expect("an answer needs a question");
            assert_eq!(message, asked, "an answer to another question");
            let is_multipoint = self.general_name(held[1]).starts_with(b"MULTIPOINT");
            assert_eq!(message == 0x07, is_multipoint, "not an agreed answer");
            self.apply(0x0c, &held);
            let how = match self.changes {
                Some(OnChange::AskAndDrop(how)) => Some(how),
                Some(OnChange::AsMeasured) if is_multipoint => Some(Hangup::AfterAnnouncing),
                _ => None,
            };
            if let Some(how) = how {
                self.closed = true;
                if how == Hangup::BeforeTheAck {
                    self.outbox.clear();
                }
            }
            return;
        }
        if self
            .refuse
            .is_some_and(|refused| change.starts_with(&refused))
        {
            return;
        }
        if self.leave_at.is_some_and(|last| change.starts_with(&last)) {
            (self.closed, self.gone) = (true, true);
            return;
        }
        let mut is_multipoint = false;
        if change[0] == 0xd8 {
            let name = self.general_name(change[1]);
            is_multipoint = name == b"MULTIPOINT_SETTING";
            assert!(
                is_multipoint || name == b"TOUCH_PANEL_SETTING",
                "{name:02x?}"
            );
            if self.changes != Some(OnChange::AsMeasured) {
                assert_eq!(is_multipoint, self.multipoint, "the wrong general setting");
            }
        }
        let question = match self.changes {
            Some(OnChange::AskThis(message)) => Some(message),
            Some(OnChange::AskAndDrop(_)) => Some(0x07),
            Some(OnChange::AsMeasured) if self.alerts && is_multipoint => Some(0x07),
            Some(OnChange::AsMeasured) if self.alerts && change[0] == 0xd8 && change[3] == 1 => {
                Some(0x0a)
            }
            _ => None,
        };
        if let Some(message) = question {
            self.held = Some((message, change.to_vec()));
            self.say(0x0c, &[0x99, 0x00, message, 1]);
            return;
        }
        if let Some(on_change @ (OnChange::Ask | OnChange::AskToReconnect)) = self.changes {
            let first = if on_change == OnChange::Ask {
                0x0a
            } else {
                0x0b
            };
            let message = first + 2 * (1 - change[3]);
            self.held = Some((message, change.to_vec()));
            self.say(0x0c, &[0x99, 0x00, message, 1]);
            return;
        }
        self.apply(table, change);
    }

    /// The name of the general setting with this number.
    fn general_name(&self, subject: u8) -> Vec<u8> {
        let ask = [0xd0, subject, 1];
        let (_, _, info) = self.replies.iter().find(|(_, q, _)| q == &ask).unwrap();
        info[5..][..usize::from(info[4])].to_vec()
    }

    /// What starts afresh with every connection.
    fn reconnect(&mut self) {
        (self.expected, self.alerts, self.held) = (0, false, None);
        self.closed = false;
        self.outbox.clear();
        self.decoder = Decoder::default();
    }

    fn apply(&mut self, table: u8, change: &[u8]) {
        if self.changes == Some(OnChange::Ignore) {
            return;
        }
        if change[0] == 0xd8 && !self.alerts {
            // As measured with the touch panel: it announces the old value, and keeps it.
            let get = [0xd6, change[1]];
            let (_, _, old) = self.replies.iter().find(|(_, q, _)| q == &get).unwrap();
            let mut old = old.clone();
            old[0] = 0xd9;
            self.say(0x0c, &old);
            return;
        }
        // A setting is asked for with the command two below the one that changes it.
        let get = [change[0] - 2, change[1]];
        let mut known = self.replies.iter();
        let i = known.position(|(kind, q, _)| *kind == table && q == &get);
        let i = i.unwrap();
        let mut reply = change.to_vec();
        reply[0] = change[0] - 1;
        if get == GUIDANCE_GET {
            // The language, which the change doesn't have.
            reply.push(self.replies[i].2[3]);
            if self.changes == Some(OnChange::MakeInAnotherLanguage) {
                reply[3] += 1;
            }
        }
        if get == EQ_GET && reply[3] > 0 {
            assert_eq!(reply[2], self.replies[i].2[2], "levels of another preset");
        } else if get == EQ_GET {
            // As measured: it fills in the levels, and remembers those of Manual. Those of
            // Bright are real, those of the others made up.
            let old = &self.replies[i].2;
            self.levels.insert(old[2], old[3..].to_vec());
            let first = match reply[2] {
                0x10 => vec![6, 9, 10, 15, 17, 17, 19],
                _ => vec![6, 10, 10, 10, 10, 10, 10],
            };
            let levels = self.levels.get(&reply[2]).cloned().unwrap_or(first);
            reply.splice(3.., levels);
        }
        if get == NOISE_GET {
            // As measured: with noise cancelling on, the level stays, and that is announced.
            if self.replies[i].2[4] == 0 && reply[4] == 0 {
                reply[6] = self.replies[i].2[6];
            }
            if self.changes == Some(OnChange::MakeAndSwitchMode) {
                reply[4] = 1 - reply[4];
            }
        }
        self.replies[i].2 = reply.clone();
        // As measured: levels of the equaliser aren't announced, all else is.
        let is_levels = get == EQ_GET && change[3] > 0;
        let is_silent = matches!(
            self.changes,
            Some(
                OnChange::MakeSilently
                    | OnChange::AskAndDrop(Hangup::BeforeTheAck | Hangup::AfterTheAck)
            )
        );
        if !is_silent && !is_levels {
            reply[0] = change[0] + 1;
            if get == GUIDANCE_GET {
                // As measured: announced without the language.
                reply.pop();
            }
            self.say(table, &reply);
        }
        // As measured: without the touch panel there is no voice assistant either.
        if change[0] == 0xd8
            && change[3] == 1
            && self.general_name(change[1]) == b"TOUCH_PANEL_SETTING"
        {
            let mut known = self.replies.iter_mut();
            let (_, _, reply) = known.find(|(_, q, _)| q == &[0xf6, 0x04]).unwrap();
            *reply = vec![0xf7, 0x04, 0xff];
            self.say(0x0c, &[0xf9, 0x04, 0xff]);
        }
    }

    fn say(&mut self, kind: u8, payload: &[u8]) {
        self.post(kind, self.seq, payload);
        self.seq = 1 - self.seq;
        self.sent += 1;
    }
}

impl Link for &mut FakeHeadset {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.closed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        self.decoder.push(bytes);
        while let Some(frame) = self.decoder.next_frame() {
            if frame.kind == ACK {
                self.acks += 1;
                continue;
            }
            let is_change = !GETS.contains(&frame.payload[0]);
            if is_change {
                assert!(self.changes.is_some(), "not a GET: {frame:02x?}");
                let is_guidance =
                    frame.kind == 0x0e && matches!(frame.payload[..], [0x48, 0x01, 0..=1]);
                assert!(
                    is_guidance
                        || frame.kind == 0x0c
                            && matches!(
                                                           frame.payload[..],
                                                           [0x28, 0x05, 0x10..=0x11, 0]
                            | [0x68, 0x17, 1, 0..=1, 0..=1, 0..=1, 0..=20]
                                                               | [0x68, 0x30, 1..=4]
                                                               | [0x94, 0x00, 0]
                                                               | [0x98, 0x00, 0x07 | 0x0a | 0x0c, 1]
                                                               | [0xd8, 0xd1..=0xd4, 0, 0..=1]
                                                               | [0xe8, 0x00..=0x01, 0..=1]
                                                               | [0xf8, 0x01, 0..=1]
                                                               | [0xf8, 0x04, 0x30]
                                                               | [0xf8, 0x0c, 0..=1, 1]
                                                               | [0xfc, 0x0c, 0..=2, 0..=3]
                                                               | [0x58, 0x00, 0x00 | 0x10..=0x17 | 0xa0..=0xa2, 0]
                                                               | [
                                                                   0x58,
                                                                   0x00,
                                                                   0xa0..=0xa2,
                                                                   6,
                                                                   0..=20,
                                                                   0..=20,
                                                                   0..=20,
                                                                   0..=20,
                                                                   0..=20,
                                                                   0..=20
                                                               ]
                                                       ),
                    "not an agreed change: {frame:02x?}"
                );
                match self.changes {
                    Some(OnChange::GoSilent) if frame.payload[0] != 0x94 => self.lose = usize::MAX,
                    Some(OnChange::LoseThenMake) => {
                        (self.lose, self.changes) = (1, Some(OnChange::Make));
                    }
                    _ => {}
                }
            }
            if self.lose > 0 {
                self.lose -= 1;
                continue;
            }
            assert_eq!(frame.seq, self.expected, "wrong sequence number");
            self.expected = 1 - frame.seq;
            self.post(ACK, 1 - frame.seq, &[]);
            if self.chatty {
                self.say(0x0c, &[0x69, 0x17, 1, 1, 1, 0, 3]);
            }
            if is_change {
                self.make(frame.kind, &frame.payload);
                continue;
            }
            let mut known = self.replies.iter();
            let found =
                known.find(|(kind, query, _)| *kind == frame.kind && *query == frame.payload);
            if let Some((kind, _, reply)) = found.cloned() {
                self.say(kind, &reply);
            }
        }
        Ok(())
    }

    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if self.outbox.is_empty() && self.closed {
            return Ok(0);
        }
        if self.outbox.is_empty() {
            std::thread::sleep(timeout);
            return Err(ErrorKind::TimedOut.into());
        }
        // Odd pieces, so frames arrive cut up.
        let n = buffer.len().min(7).min(self.outbox.len());
        for (slot, byte) in buffer.iter_mut().zip(self.outbox.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}

/// A fake headset that several connections use, one after the other.
#[derive(Clone)]
struct Shared(Rc<RefCell<FakeHeadset>>);

impl Link for Shared {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        (&mut *self.0.borrow_mut()).send(bytes)
    }

    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        (&mut *self.0.borrow_mut()).receive(buffer, timeout)
    }
}

fn read_from(headset: &mut FakeHeadset) -> anyhow::Result<Readout> {
    let short = Duration::from_millis(20);
    read(&mut Session::new(headset).with_waits(short, short))
}

fn row<'a>(rows: &'a [(String, String)], label: &str) -> &'a str {
    let found = rows.iter().find(|(l, _)| l.trim() == label);
    &found.unwrap_or_else(|| panic!("no {label}")).1
}

#[test]
fn reads_an_xm5() {
    let mut headset = FakeHeadset::new(XM5);
    let readout = read_from(&mut headset).unwrap();
    assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
    assert_eq!(
        (&*readout.model, &*readout.firmware),
        ("WH-1000XM5", "2.3.1")
    );
    assert!(readout.unanswered.is_empty());

    let rows = rows(&readout.replies);
    for (label, value) in [
        ("Battery", "73%"),
        ("Codec", "LDAC"),
        ("Noise control", "noise cancelling (ambient level 20)"),
        ("Equaliser", "Manual"),
        ("Clear Bass", "+10"),
        ("400 Hz", "+10"),
        ("1000 Hz", "+7"),
        ("2500 Hz", "0"),
        ("6300 Hz", "+3"),
        ("16000 Hz", "+6"),
        ("DSEE", "on"),
        ("Speak-to-Chat", "off"),
        ("Touch panel", "on"),
        ("Multipoint", "on"),
        ("Pause when removed", "on"),
        ("Auto power off", "when taken off"),
    ] {
        assert_eq!(row(&rows, label), value, "{label}");
    }
}

#[test]
fn survives_lost_queries_and_unasked_messages() {
    let calm = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    let mut headset = FakeHeadset::new(XM5);
    (headset.lose, headset.chatty) = (2, true);
    assert_eq!(read_from(&mut headset).unwrap(), calm);
}

#[test]
fn gives_up_on_a_silent_headset() {
    let mut headset = FakeHeadset::new(XM5);
    headset.lose = usize::MAX;
    let error = read_from(&mut headset).unwrap_err().to_string();
    assert_eq!(error, "the headset doesn't respond");
}

#[test]
fn refuses_the_older_protocol() {
    // What a WH-1000XM3 answers.
    let mut headset = FakeHeadset::new(XM5).with(&[0, 0], Some(&[1, 0, 0x40, 0x10]));
    let error = read_from(&mut headset).unwrap_err().to_string();
    assert!(error.contains("older protocol"), "{error}");
}

/// The recording with the numbers of the touch panel and multipoint the other way around.
fn with_names_swapped() -> String {
    let recording = XM5.replace("d0 d1 01 | d1 d1", "swap | d1 d1");
    let recording = recording.replace("d0 d2 01 | d1 d2", "d0 d1 01 | d1 d1");
    recording.replace("swap | d1 d1", "d0 d2 01 | d1 d2")
}

#[test]
fn settings_are_found_by_name_not_by_number() {
    let recording = with_names_swapped();
    let mut headset = FakeHeadset::new(&recording).with(&[0xd6, 0xd1], Some(&[0xd7, 0xd1, 0, 1]));
    let settings = Settings::decode(&read_from(&mut headset).unwrap().replies);
    assert_eq!(
        (settings.multipoint, settings.touch_panel),
        (Some(false), Some(true))
    );
}

/// The message layout of the WH-1000XM6, from a capture in sonyctl's `MDR_PROBE_RESULTS.md`.
#[test]
fn noise_control_of_an_xm6() {
    let decode = |reply: &str| {
        let replies = Replies::from([("noise_control".to_owned(), Bytes(unhex(reply)))]);
        Settings::decode(&replies).noise_control.unwrap()
    };
    let auto = decode("67 19 01 01 01 00 14 01 00");
    assert_eq!(
        (auto.mode, auto.auto_ambient),
        (NoiseMode::Ambient, Some(true))
    );
    let off = decode("67 19 01 00 01 01 05 00 00");
    assert_eq!(
        (off.mode, off.ambient_level, off.focus_on_voice),
        (NoiseMode::Off, 5, true)
    );
}

/// Ten bands without Clear Bass and 13 steps, as mos9527 describes the WH-1000XM6. The
/// frequencies are made up.
#[test]
fn equalizer_with_ten_bands() {
    let bands: String = (1..=10).map(|n| format!(" 01 00 {n:02x}")).collect();
    let replies = Replies::from([
        ("eq_capability".to_owned(), Bytes(unhex("51 04 0a 0d 00"))),
        (
            "eq_bands".to_owned(),
            Bytes(unhex(&format!("5b 00 0a{bands}"))),
        ),
        (
            "eq".to_owned(),
            Bytes(unhex("57 00 a1 0a 00 01 02 03 04 05 06 07 08 0c")),
        ),
    ]);
    let eq = Settings::decode(&replies).equalizer.unwrap();
    assert_eq!(
        (&*eq.preset.to_string(), eq.clear_bass, eq.bands.len()),
        ("Custom 1", None, 10)
    );
    assert_eq!(
        (eq.bands[0].level, eq.bands[6].level, eq.bands[9].level),
        (-6, 0, 6)
    );
}

#[test]
fn unknown_or_short_replies_are_shown_as_bytes() {
    let mut headset = FakeHeadset::new(XM5)
        .with(&[0xe6, 0x01], Some(&[0xe7, 0x01, 0x77]))
        .with(&[0x56, 0x00], Some(&[0x57, 0x00, 0xa0, 6, 1]));
    let replies = read_from(&mut headset).unwrap().replies;
    assert_eq!(Settings::decode(&replies).dsee, None);
    let rows = rows(&replies);
    assert_eq!(row(&rows, "Dsee"), "e7 01 77 (not decoded)");
    assert_eq!(row(&rows, "Eq"), "57 00 a0 06 01 (not decoded)");
    // Nothing in any reply may crash the decoding, however it is cut off.
    for (key, reply) in &replies {
        for length in 0..reply.0.len() {
            let mut cut = replies.clone();
            cut.insert(key.clone(), Bytes(reply.0[..length].to_vec()));
            earcup::settings::rows(&cut);
        }
    }
}

/// A new directory under the target directory, removed at the end of the test.
struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

#[test]
fn backups_read_back_and_never_overwrite() {
    let directory = TestDir::new("backups");
    let readout = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    let old = Backup::new(&readout, at(1_000)).unwrap();
    let new = Backup::new(&readout, at(2_000)).unwrap();
    let path = |b: &Backup| directory.0.join(b.default_name());
    old.save(&path(&old)).unwrap();
    new.save(&path(&new)).unwrap();
    assert!(old.save(&path(&old)).is_err(), "must not overwrite");

    let (found, loaded) = latest(&directory.0, "WH-1000XM5").unwrap();
    assert_eq!((found, &loaded), (path(&new), &new));
    assert!(latest(&directory.0, "WH-1000XM6").is_err());

    assert!(!loaded.replies.contains_key("battery"));
    assert_eq!(
        loaded.replies["eq"].0,
        unhex("57 00 a0 06 14 14 11 0a 0d 10")
    );
    assert_eq!(loaded.settings["equalizer"]["clear_bass"], 10);
    assert!(differences(&loaded.replies, &readout.replies).is_empty());
}

#[test]
fn a_backup_with_a_hole_is_refused() {
    let mut headset = FakeHeadset::new(XM5).with(&[0x56, 0x00], None);
    let readout = read_from(&mut headset).unwrap();
    assert_eq!(readout.unanswered, ["eq"]);
    let error = Backup::new(&readout, at(0)).unwrap_err().to_string();
    assert!(error.contains("didn't answer about eq"), "{error}");
}

#[test]
fn differences_name_the_setting() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    let mut changed = FakeHeadset::new(XM5)
        .with(&[0x56, 0], Some(&unhex("57 00 a0 06 14 14 11 0a 0d 0f")))
        .with(&[0x22, 0], Some(&[0x23, 0, 12, 1]));
    let after = read_from(&mut changed).unwrap();
    let found = differences(&before.replies, &after.replies);
    let expected = ("  16000 Hz".to_owned(), "+6".to_owned(), "+5".to_owned());
    assert_eq!(found, [expected], "the battery level isn't a setting");
}

fn set_level(headset: &mut FakeHeadset, level: &str) -> anyhow::Result<Changed<NoiseControl>> {
    set(headset, NoiseSetting::AmbientLevel(level.parse().unwrap()))
}

fn set(headset: &mut FakeHeadset, setting: NoiseSetting) -> anyhow::Result<Changed<NoiseControl>> {
    let short = Duration::from_millis(20);
    let mut session = Session::new(headset).with_waits(short, short);
    let functions = identify(&mut session)?.functions;
    set_noise_control(&mut session, &functions, setting)
}

/// In ambient sound mode at level 20, unlike the recording.
fn changeable(on_change: OnChange) -> FakeHeadset {
    let mut headset = FakeHeadset::new(XM5).with(&NOISE_GET, Some(&unhex("67 17 01 01 01 00 14")));
    headset.changes = Some(on_change);
    headset
}

#[test]
fn changes_the_ambient_level_only() {
    let before = read_from(&mut changeable(OnChange::Make)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = changeable(on_change);
            headset.chatty = chatty;
            let changed = set_level(&mut headset, "12").unwrap();
            assert_eq!(
                changed.before.to_string(),
                "ambient sound (ambient level 20)"
            );
            assert_eq!(
                changed.after.to_string(),
                "ambient sound (ambient level 12)"
            );
            assert_eq!(headset.changed, [unhex("68 17 01 01 01 00 0c")]);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");

            (headset.expected, headset.changes) = (0, None);
            let after = read_from(&mut headset).unwrap();
            let found = differences(&before.replies, &after.replies);
            let [(label, _, now)] = &found[..] else {
                panic!("{found:?}");
            };
            assert_eq!(
                (&**label, &**now),
                ("Noise control", "ambient sound (ambient level 12)")
            );
        }
    }
}

#[test]
fn a_lost_change_is_sent_again() {
    let mut headset = changeable(OnChange::LoseThenMake);
    let changed = set_level(&mut headset, "12").unwrap();
    assert_eq!(changed.after.ambient_level, 12);
    assert!(headset.changes == Some(OnChange::Make), "it was lost once");
    assert_eq!(headset.changed.len(), 1);
}

#[test]
fn nothing_is_sent_when_there_is_nothing_to_change() {
    let changed = set_level(&mut FakeHeadset::new(XM5), "20").unwrap();
    assert_eq!(changed.before, changed.after);
}

#[test]
fn a_change_that_did_not_stick_is_an_error() {
    for (on_change, has) in [
        (OnChange::Ignore, "ambient sound (ambient level 20)"),
        (
            OnChange::MakeAndSwitchMode,
            "noise cancelling (ambient level 12)",
        ),
    ] {
        let error = set_level(&mut changeable(on_change), "12").unwrap_err();
        let expected = format!(
            "the headset didn't keep the change: asked for ambient sound (ambient level 12), \
             but it has {has}"
        );
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn an_unanswered_change_is_reported_as_unsure() {
    let error = set_level(&mut changeable(OnChange::GoSilent), "12").unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains("may or may not have changed"), "{error}");
    assert!(error.contains("doesn't respond"), "{error}");
}

/// The fake fails the test if any change is sent here.
#[test]
fn the_level_and_focus_on_voice_are_refused_outside_ambient_sound_mode() {
    for (reply, mode) in [
        ("67 17 01 01 00 00 14", "noise cancelling"),
        ("67 17 01 00 01 00 14", "off"),
    ] {
        let headset_like = |reply| FakeHeadset::new(XM5).with(&NOISE_GET, Some(&unhex(reply)));
        let error = set_level(&mut headset_like(reply), "12")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("only be set in ambient sound mode"),
            "{error}"
        );
        assert!(error.contains(mode), "{error}");
        let error = set(&mut headset_like(reply), NoiseSetting::FocusOnVoice(true)).unwrap_err();
        assert!(
            error.to_string().contains("focus on voice can only"),
            "{error}"
        );
    }
}

/// The fake fails the test if any change is sent here.
#[test]
fn no_change_from_an_unknown_state_or_to_another_message_type() {
    let mut odd = FakeHeadset::new(XM5).with(&NOISE_GET, Some(&unhex("67 17 01 01 07 00 14")));
    let error = set_level(&mut odd, "12").unwrap_err().to_string();
    assert!(error.contains("67 17 01 01 07 00 14"), "{error}");

    // The function list of a headset with the WH-1000XM6's message (6d) instead of 6b.
    let recording = XM5.replace(" 6b 06 ", " 6d 06 ");
    let error = set_level(&mut FakeHeadset::new(&recording), "12").unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");
}

#[test]
fn a_change_makes_a_backup_only_if_there_is_none() {
    let directory = TestDir::new("ensure");
    let short = Duration::from_millis(20);
    let ensure_backup = || {
        let mut headset = FakeHeadset::new(XM5);
        let mut session = Session::new(&mut headset).with_waits(short, short);
        ensure(&mut session, &directory.0, "WH-1000XM5").unwrap()
    };
    let made = ensure_backup().expect("a first backup");
    assert_eq!(latest(&directory.0, "WH-1000XM5").unwrap().0, made);
    assert_eq!(ensure_backup(), None);
}

#[test]
fn switches_the_mode_and_focus_on_voice() {
    use NoiseMode::{Ambient, Cancelling, Off};
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Make);
    for (setting, sent) in [
        (NoiseSetting::Mode(Ambient), "68 17 01 01 01 00 14"),
        (NoiseSetting::FocusOnVoice(true), "68 17 01 01 01 01 14"),
        (NoiseSetting::Mode(Off), "68 17 01 00 00 01 14"),
        (NoiseSetting::Mode(Cancelling), "68 17 01 01 00 01 14"),
        (NoiseSetting::Mode(Ambient), "68 17 01 01 01 01 14"),
        (NoiseSetting::FocusOnVoice(false), "68 17 01 01 01 00 14"),
    ] {
        headset.expected = 0;
        set(&mut headset, setting).unwrap();
        assert_eq!(headset.changed.pop().unwrap(), unhex(sent), "{setting:?}");
        // Again: there is nothing left to change.
        headset.expected = 0;
        let again = set(&mut headset, setting).unwrap();
        assert_eq!(again.before, again.after);
        assert!(headset.changed.is_empty());
    }
}

/// Once off, the headset may still report which mode it was in.
#[test]
fn off_is_off_whatever_mode_comes_with_it() {
    let mut headset = changeable(OnChange::MakeAndSwitchMode);
    let changed = set(&mut headset, NoiseSetting::Mode(NoiseMode::Off)).unwrap();
    assert_eq!(changed.after.mode, NoiseMode::Off);
}

/// The fake fails the test if any change is sent here.
#[test]
fn a_reported_level_of_0_is_not_used_for_ambient_sound() {
    let mut headset = FakeHeadset::new(XM5).with(&NOISE_GET, Some(&unhex("67 17 01 01 00 00 00")));
    let error = set(&mut headset, NoiseSetting::Mode(NoiseMode::Ambient)).unwrap_err();
    assert!(error.to_string().contains("nothing changed"), "{error}");
}

#[test]
fn changes_the_noise_button_only() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    let short = Duration::from_millis(20);
    let set_button = |headset: &mut FakeHeadset, modes: &[NoiseMode]| {
        headset.expected = 0;
        let mut session = Session::new(headset).with_waits(short, short);
        let functions = identify(&mut session)?.functions;
        let button = NoiseButton::from_modes(modes).unwrap();
        set_noise_button(&mut session, &functions, button)
    };
    use NoiseMode::{Ambient, Cancelling, Off};

    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Make);
    let changed = set_button(&mut headset, &[Off, Cancelling, Ambient]).unwrap();
    assert_eq!(changed.before, NoiseButton::CancellingAmbient);
    assert_eq!(changed.after, NoiseButton::CancellingAmbientOff);
    assert_eq!(headset.changed, [unhex("68 30 01")]);

    headset.expected = 0;
    let after = read_from(&mut headset).unwrap();
    let found = differences(&before.replies, &after.replies);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "Noise button");

    // Nothing is sent for what it already is, nor to a headset without this function.
    headset.changes = None;
    set_button(&mut headset, &[Cancelling, Ambient, Off]).unwrap();
    let recording = XM5.replace(" 69 1a ", " 15 1a ");
    let error = set_button(&mut FakeHeadset::new(&recording), &[Ambient, Off]).unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");

    headset.changes = Some(OnChange::Ignore);
    let error = set_button(&mut headset, &[Ambient, Off]).unwrap_err();
    assert!(error.to_string().contains("didn't keep"), "{error}");
}

#[test]
fn the_noise_button_takes_two_or_three_different_modes() {
    use NoiseMode::{Ambient, Cancelling, Off};
    for modes in [
        &[][..],
        &[Off],
        &[Off, Off],
        &[Off, Ambient, Off],
        &[Off, Ambient, Cancelling, Off],
    ] {
        assert_eq!(NoiseButton::from_modes(modes), None, "{modes:?}");
    }
}

fn choose(headset: &mut FakeHeadset, preset: &str) -> anyhow::Result<Changed<Preset>> {
    headset.expected = 0;
    let short = Duration::from_millis(20);
    let mut session = Session::new(headset).with_waits(short, short);
    let functions = identify(&mut session)?.functions;
    set_preset(&mut session, &functions, preset)
}

#[test]
fn chooses_an_equaliser_preset_and_goes_back() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            for (name, sent, from, to) in [
                ("bright", "58 00 10 00", "Manual", "Bright"),
                ("bass-boost", "58 00 16 00", "Bright", "Bass Boost"),
                ("Custom 1", "58 00 a1 00", "Bass Boost", "Custom 1"),
                ("OFF", "58 00 00 00", "Custom 1", "Off"),
                ("manual", "58 00 a0 00", "Off", "Manual"),
            ] {
                let changed = choose(&mut headset, name).unwrap();
                assert_eq!(headset.changed.pop().unwrap(), unhex(sent), "{name}");
                assert!(headset.changed.is_empty(), "one message");
                assert_eq!(changed.before.to_string(), from);
                assert_eq!(changed.after.to_string(), to);
            }
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
        }
    }
}

/// The fake fails the test if any change is sent here.
#[test]
fn no_preset_is_sent_without_need_or_knowledge() {
    let changed = choose(&mut FakeHeadset::new(XM5), "manual").unwrap();
    assert_eq!(changed.before, changed.after);

    // Heavy is a preset, but not one of this headset.
    for name in ["heavy", "loud", "", "a0"] {
        let error = choose(&mut FakeHeadset::new(XM5), name).unwrap_err();
        let expected = format!(
            "nothing changed: the headset has no preset \"{name}\". It has Off, Bright, Excited, \
             Mellow, Relaxed, Vocal, Treble Boost, Bass Boost, Speech, Manual, Custom 1, Custom 2"
        );
        assert_eq!(error.to_string(), expected);
    }

    for (query, reply) in [
        (&[0x56, 0][..], "57 00 ff 06 14 14 11 0a 0d 10"),
        (&[0x56, 0], "57 00 a0 06 14 14"),
        (&[0x50, 0, 1], "51 00 06 15 0c 00 00 10 00"),
        (&[0x50, 0, 1], "51 00 06 15 01 10 00 11"),
    ] {
        let mut odd = FakeHeadset::new(XM5).with(query, Some(&unhex(reply)));
        let error = choose(&mut odd, "bright").unwrap_err().to_string();
        assert!(error.contains("nothing changed"), "{error}");
        assert!(error.contains(reply), "{error}");
    }

    let recording = XM5.replace(" 50 0a ", " 15 0a ");
    let error = choose(&mut FakeHeadset::new(&recording), "bright").unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");
}

#[test]
fn a_preset_that_did_not_stick_is_an_error() {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = choose(&mut headset, "bright").unwrap_err().to_string();
    let expected = "the headset didn't keep the change: asked for Bright, but it has Manual";
    assert_eq!(error, expected);
}

fn level(headset: &mut FakeHeadset, levels: &[&str]) -> anyhow::Result<Changed<Equalizer>> {
    headset.expected = 0;
    let short = Duration::from_millis(20);
    let mut session = Session::new(headset).with_waits(short, short);
    let functions = identify(&mut session)?.functions;
    let levels: Vec<_> = levels.iter().map(|text| text.parse().unwrap()).collect();
    set_levels(&mut session, &functions, &levels)
}

#[test]
fn changes_one_level_and_puts_all_back() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            level(&mut headset, &["400=9"]).unwrap();
            assert_eq!(headset.changed, [unhex("58 00 a0 06 14 13 11 0a 0d 10")]);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");

            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = ("  400 Hz".to_owned(), "+10".to_owned(), "+9".to_owned());
            assert_eq!(differences(&before.replies, &after.replies), [expected]);

            // Even if all were lost, one message brings them back.
            let flat = [
                "clear-bass=0",
                "400=0",
                "1000=0",
                "2500=0",
                "6300=0",
                "16000=0",
            ];
            level(&mut headset, &flat).unwrap();
            assert_eq!(headset.changed[1], unhex("58 00 a0 06 0a 0a 0a 0a 0a 0a"));
            let own = [
                "16000=6",
                "6300=3",
                "2500=0",
                "1000=7",
                "400=10",
                "clear-bass=10",
            ];
            level(&mut headset, &own).unwrap();
            assert_eq!(headset.changed[2], unhex("58 00 a0 06 14 14 11 0a 0d 10"));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
        }
    }
}

/// The fake fails the test if any change is sent here.
#[test]
fn no_levels_are_sent_without_need_or_knowledge() {
    let changed = level(&mut FakeHeadset::new(XM5), &["400=10", "2500=0"]).unwrap();
    assert_eq!(changed.before, changed.after);

    for (levels, expected) in [
        (&["400=11"][..], "400 Hz is from -10 to 10"),
        (&["clear-bass=-11"], "Clear Bass is from -10 to 10"),
        (&["400=32767"], "from -10 to 10"),
        (&["400=1", "400=2"], "400 Hz is given twice"),
        (
            &["500=1"],
            "no band 500 Hz. It has Clear Bass, 400 Hz, 1000 Hz, 2500 Hz, 6300 Hz, 16000 Hz",
        ),
    ] {
        let error = level(&mut FakeHeadset::new(XM5), levels).unwrap_err();
        let error = error.to_string();
        assert!(error.starts_with("nothing changed: "), "{error}");
        assert!(error.contains(expected), "{error}");
    }

    for (query, reply) in [
        // A fixed preset, a level that is too high, levels cut off.
        (&[0x56, 0][..], "57 00 10 06 14 14 11 0a 0d 10"),
        (&[0x56, 0], "57 00 a0 06 15 14 11 0a 0d 10"),
        (&[0x56, 0], "57 00 a0 06 14 14 11 0a 0d"),
        // No middle step, a band too few, an unknown unit.
        (&[0x50, 0, 1], "51 00 06 14 00"),
        (&[0x5a, 0], "5b 00 04 01 01 90 01 03 e8 01 09 c4 01 18 9c"),
        (
            &[0x5a, 0],
            "5b 00 06 10 00 01 07 01 90 01 03 e8 01 09 c4 01 18 9c 01 3e 80",
        ),
    ] {
        let mut odd = FakeHeadset::new(XM5).with(query, Some(&unhex(reply)));
        let error = level(&mut odd, &["400=1"]).unwrap_err().to_string();
        assert!(error.starts_with("nothing changed: "), "{error}");
    }
}

#[test]
fn levels_that_did_not_stick_are_an_error() {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = level(&mut headset, &["400=9"]).unwrap_err().to_string();
    assert!(error.contains("didn't keep the change"), "{error}");
    assert!(error.contains("400 Hz +9"), "{error}");
    assert!(
        error.contains("it has Manual (Clear Bass +10, 400 Hz +10"),
        "{error}"
    );
}

/// Makes a change over a new connection.
fn connected<'a, T>(
    headset: &'a mut FakeHeadset,
    change: impl FnOnce(&mut Session<&'a mut FakeHeadset>, &Functions) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    headset.reconnect();
    let short = Duration::from_millis(20);
    let mut session = Session::new(headset).with_waits(short, short);
    let functions = identify(&mut session)?.functions;
    change(&mut session, &functions)
}

fn switch_dsee(headset: &mut FakeHeadset, on: bool) -> anyhow::Result<Changed<bool>> {
    connected(headset, |session, functions| {
        set_dsee(session, functions, on)
    })
}

#[test]
fn switches_dsee_off_and_on() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            let changed = switch_dsee(&mut headset, false).unwrap();
            assert_eq!((changed.before, changed.after), (true, false));
            assert_eq!(headset.changed, [unhex("e8 01 00")]);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");

            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = ("DSEE".to_owned(), "on".to_owned(), "off".to_owned());
            assert_eq!(differences(&before.replies, &after.replies), [expected]);

            switch_dsee(&mut headset, true).unwrap();
            assert_eq!(headset.changed[1..], [unhex("e8 01 01")]);
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
        }
    }
}

/// The fake fails the test if any change is sent here.
#[test]
fn dsee_is_not_sent_without_need_or_knowledge() {
    let changed = switch_dsee(&mut FakeHeadset::new(XM5), true).unwrap();
    assert_eq!((changed.before, changed.after), (true, true));

    let mut odd = FakeHeadset::new(XM5).with(&[0xe6, 0x01], Some(&unhex("e7 01 02")));
    let error = switch_dsee(&mut odd, false).unwrap_err().to_string();
    assert!(error.starts_with("nothing changed: "), "{error}");
    assert!(error.contains("e7 01 02"), "{error}");

    let recording = XM5.replace(" e2 0f ", " 15 0f ");
    let error = switch_dsee(&mut FakeHeadset::new(&recording), false).unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");
}

#[test]
fn dsee_that_did_not_stick_is_an_error() {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = switch_dsee(&mut headset, false).unwrap_err().to_string();
    let expected = "the headset didn't keep the change: asked for off, but it has on";
    assert_eq!(error, expected);
}

fn switch_chat(headset: &mut FakeHeadset, on: bool) -> anyhow::Result<Changed<bool>> {
    connected(headset, |session, functions| {
        set_speak_to_chat(session, functions, on)
    })
}

fn chat_option(
    headset: &mut FakeHeadset,
    option: ChatOption,
) -> anyhow::Result<Changed<ChatOptions>> {
    connected(headset, |session, functions| {
        set_chat_option(session, functions, option)
    })
}

#[test]
fn switches_speak_to_chat_and_its_options_and_back() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            let changed = switch_chat(&mut headset, true).unwrap();
            assert_eq!((changed.before, changed.after), (false, true));
            for option in [
                ChatOption::Sensitivity(Sensitivity::Low),
                ChatOption::Timeout(Timeout::Never),
            ] {
                chat_option(&mut headset, option).unwrap();
            }
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = [
                ("Speak-to-Chat", "off", "on"),
                (
                    "  Options",
                    "sensitivity auto, timeout standard",
                    "sensitivity low, timeout never",
                ),
            ];
            let expected = expected.map(|(a, b, c)| (a.to_owned(), b.to_owned(), c.to_owned()));
            assert_eq!(differences(&before.replies, &after.replies), expected);

            for option in [
                ChatOption::Timeout(Timeout::Standard),
                ChatOption::Sensitivity(Sensitivity::Auto),
            ] {
                chat_option(&mut headset, option).unwrap();
            }
            switch_chat(&mut headset, false).unwrap();
            let sent = [
                "f8 0c 00 01",
                "fc 0c 02 01",
                "fc 0c 02 03",
                "fc 0c 02 01",
                "fc 0c 00 01",
                "f8 0c 01 01",
            ];
            assert_eq!(headset.changed, sent.map(unhex));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
        }
    }
}

/// The fake fails the test if any change is sent here.
#[test]
fn speak_to_chat_is_not_sent_without_need_or_knowledge() {
    let auto = ChatOption::Sensitivity(Sensitivity::Auto);
    let changed = switch_chat(&mut FakeHeadset::new(XM5), false).unwrap();
    assert_eq!(changed.before, changed.after);
    let changed = chat_option(&mut FakeHeadset::new(XM5), auto).unwrap();
    assert_eq!(changed.before, changed.after);

    let mut odd = FakeHeadset::new(XM5).with(&[0xf6, 0x0c], Some(&unhex("f7 0c 02 01")));
    let error = switch_chat(&mut odd, true).unwrap_err().to_string();
    assert!(error.contains("f7 0c 02 01"), "{error}");
    let mut odd = FakeHeadset::new(XM5).with(&[0xfa, 0x0c], Some(&unhex("fb 0c 00 07")));
    let error = chat_option(&mut odd, ChatOption::Sensitivity(Sensitivity::Low)).unwrap_err();
    assert!(error.to_string().contains("fb 0c 00 07"), "{error}");

    let recording = XM5.replace(" fc 09 ", " 15 09 ");
    let error = switch_chat(&mut FakeHeadset::new(&recording), true).unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");
}

#[test]
fn speak_to_chat_that_did_not_stick_is_an_error() {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = switch_chat(&mut headset, true).unwrap_err().to_string();
    assert!(error.contains("asked for on, but it has off"), "{error}");
    let error = chat_option(&mut headset, ChatOption::Timeout(Timeout::Long)).unwrap_err();
    let expected = "the headset didn't keep the change: asked for sensitivity auto, timeout long, \
                    but it has sensitivity auto, timeout standard";
    assert_eq!(error.to_string(), expected);
}

fn switch_pause(headset: &mut FakeHeadset, on: bool) -> anyhow::Result<Changed<bool>> {
    connected(headset, |session, functions| {
        set_pause_when_removed(session, functions, on)
    })
}

#[test]
fn switches_pause_when_removed_off_and_on() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            let changed = switch_pause(&mut headset, false).unwrap();
            assert_eq!((changed.before, changed.after), (true, false));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = ["Pause when removed", "on", "off"].map(str::to_owned);
            assert_eq!(
                differences(&before.replies, &after.replies),
                [expected.into()]
            );

            switch_pause(&mut headset, true).unwrap();
            assert_eq!(headset.changed, [unhex("f8 01 01"), unhex("f8 01 00")]);
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
        }
    }
}

#[test]
fn pause_when_removed_needs_a_known_state_and_has_to_stick() {
    // The fake fails the test if any change is sent in these three.
    let changed = switch_pause(&mut FakeHeadset::new(XM5), true).unwrap();
    assert_eq!((changed.before, changed.after), (true, true));
    let mut odd = FakeHeadset::new(XM5).with(&[0xf6, 0x01], Some(&unhex("f7 01 05")));
    let error = switch_pause(&mut odd, false).unwrap_err().to_string();
    assert!(error.contains("f7 01 05"), "{error}");
    let recording = XM5.replace(" f1 23 ", " 15 23 ");
    let error = switch_pause(&mut FakeHeadset::new(&recording), false).unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");

    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = switch_pause(&mut headset, false).unwrap_err().to_string();
    assert!(error.contains("asked for off, but it has on"), "{error}");
}

fn switch_touch(headset: &mut FakeHeadset, on: bool) -> anyhow::Result<Changed<bool>> {
    let changed = connected(headset, |session, functions| {
        set_touch_panel(session, functions, on)
    });
    let (panel, assistant) = changed?;
    if panel.before && !panel.after {
        let expected = (Some("the phone's own"), Some("none"));
        assert_eq!((assistant.before, assistant.after), expected);
    } else {
        assert_eq!(assistant.before, assistant.after);
    }
    Ok(panel)
}

/// The fake also fails the test if the number isn't the touch panel's.
#[test]
fn switches_the_touch_panel_whichever_number_it_has() {
    for (recording, sent) in [
        (XM5.to_owned(), ["d8 d1 00 01", "d8 d1 00 00"]),
        (with_names_swapped(), ["d8 d2 00 01", "d8 d2 00 00"]),
    ] {
        let before = read_from(&mut FakeHeadset::new(&recording)).unwrap();
        for on_change in [OnChange::Make, OnChange::MakeSilently] {
            let mut headset = FakeHeadset::new(&recording);
            (headset.changes, headset.chatty) = (Some(on_change), true);
            let changed = switch_touch(&mut headset, false).unwrap();
            assert_eq!((changed.before, changed.after), (true, false));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = [
                ["Touch panel", "on", "off"],
                ["Voice assistant", "the phone's own", "none"],
            ];
            let expected = expected.map(|row| row.map(str::to_owned).into());
            assert_eq!(differences(&before.replies, &after.replies), expected);

            switch_touch(&mut headset, true).unwrap();
            let changed = connected(&mut headset, set_phone_assistant).unwrap();
            assert_eq!((changed.before, changed.after), ("none", "the phone's own"));
            let [off, on] = sent;
            let sent = ["94 00 00", off, "94 00 00", on, "94 00 00", "f8 04 30"];
            assert_eq!(headset.changed, sent.map(unhex));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
        }
    }
}

#[test]
fn a_question_about_the_touch_panel_gets_a_yes() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for chatty in [false, true] {
        let mut headset = FakeHeadset::new(XM5);
        (headset.changes, headset.chatty) = (Some(OnChange::Ask), chatty);
        let changed = switch_touch(&mut headset, false).unwrap();
        assert_eq!((changed.before, changed.after), (true, false));
        let changed = switch_touch(&mut headset, true).unwrap();
        assert_eq!((changed.before, changed.after), (false, true));
        let sent = [
            "94 00 00",
            "d8 d1 00 01",
            "98 00 0a 01",
            "94 00 00",
            "d8 d1 00 00",
            "98 00 0c 01",
        ];
        assert_eq!(headset.changed, sent.map(unhex));
        assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
        headset.changes = Some(OnChange::Make);
        connected(&mut headset, set_phone_assistant).unwrap();
        headset.expected = 0;
        let after = read_from(&mut headset).unwrap();
        assert_eq!(differences(&before.replies, &after.replies), []);
    }
}

/// The fake fails the test if any change is sent in the first three.
#[test]
fn the_voice_assistant_needs_a_known_state_and_has_to_stick() {
    let changed = connected(&mut FakeHeadset::new(XM5), set_phone_assistant).unwrap();
    assert_eq!(changed.before, changed.after);
    let with = |reply| FakeHeadset::new(XM5).with(&[0xf6, 0x04], Some(&unhex(reply)));
    let error = connected(&mut with("f7 04 77"), set_phone_assistant).unwrap_err();
    assert!(error.to_string().contains("f7 04 77"), "{error}");
    let recording = XM5.replace(" f4 14 ", " 15 14 ");
    let error = connected(&mut FakeHeadset::new(&recording), set_phone_assistant).unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");

    let mut headset = with("f7 04 ff");
    headset.changes = Some(OnChange::Ignore);
    let error = connected(&mut headset, set_phone_assistant).unwrap_err();
    let expected = "the headset didn't keep the change: asked for the phone's own, but it has none";
    assert_eq!(error.to_string(), expected);
}

#[test]
fn another_question_is_shown_and_not_answered() {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::AskToReconnect);
    let error = format!("{:#}", switch_touch(&mut headset, false).unwrap_err());
    let expected = "touch panel: the headset asks for a confirmation first (alert 0b, type 01), \
                    which earcup doesn't give: asked for off, but it has on";
    assert_eq!(error, expected);
    assert_eq!(headset.changed, ["94 00 00", "d8 d1 00 01"].map(unhex));

    // A headset that can't ask isn't told that it may.
    let recording = XM5.replace(" 90 ff ", " 15 ff ");
    let mut headset = FakeHeadset::new(&recording);
    headset.changes = Some(OnChange::Make);
    let error = format!("{:#}", switch_touch(&mut headset, false).unwrap_err());
    assert!(error.contains("didn't keep the change"), "{error}");
    assert_eq!(headset.changed, [unhex("d8 d1 00 01")]);
}

#[test]
fn the_touch_panel_needs_a_known_state_and_has_to_stick() {
    // The fake fails the test if any change is sent in the first four.
    let changed = switch_touch(&mut FakeHeadset::new(XM5), true).unwrap();
    assert_eq!((changed.before, changed.after), (true, true));

    let mut odd = FakeHeadset::new(XM5).with(&[0xd6, 0xd1], Some(&unhex("d7 d1 01 00")));
    let error = switch_touch(&mut odd, false).unwrap_err();
    assert!(format!("{error:#}").contains("d7 d1 01 00"), "{error:#}");

    // One letter less: another setting.
    let other = "d1 d1 00 01 12 4f 55 43 48 5f 50 41 4e 45 4c 5f 53 45 54 54 49 4e 47 00";
    let mut other = FakeHeadset::new(XM5).with(&[0xd0, 0xd1, 1], Some(&unhex(other)));
    let error = switch_touch(&mut other, false).unwrap_err().to_string();
    assert!(error.contains("no setting for a touch panel"), "{error}");

    let mut quiet = FakeHeadset::new(XM5).with(&[0xd0, 0xd1, 1], None);
    assert!(switch_touch(&mut quiet, false).is_err());

    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = format!("{:#}", switch_touch(&mut headset, false).unwrap_err());
    let expected = "touch panel: the headset didn't keep the change: asked for off, but it has on";
    assert_eq!(error, expected);
}

fn try_multipoint(headset: &mut FakeHeadset, on: bool) -> anyhow::Result<Multipoint> {
    headset.multipoint = true;
    connected(headset, |session, functions| {
        set_multipoint(session, functions, on)
    })
}

fn switch_multipoint(headset: &mut FakeHeadset, on: bool) -> anyhow::Result<Changed<bool>> {
    match try_multipoint(headset, on)? {
        Multipoint::Changed(changed) => Ok(changed),
        Multipoint::Dropped => panic!("the connection was lost"),
    }
}

#[test]
fn multipoint_drops_the_connection_and_is_read_over_a_new_one() {
    for (recording, subject) in [(XM5.to_owned(), 0xd2), (with_names_swapped(), 0xd1)] {
        let before = read_from(&mut FakeHeadset::new(&recording)).unwrap();
        for how in [
            Hangup::BeforeTheAck,
            Hangup::AfterTheAck,
            Hangup::AfterAnnouncing,
        ] {
            let mut headset = FakeHeadset::new(&recording);
            headset.changes = Some(OnChange::AskAndDrop(how));
            for (on, value) in [(false, 1), (true, 0)] {
                headset.changed.clear();
                let result = try_multipoint(&mut headset, on).unwrap();
                assert_eq!(result, Multipoint::Dropped);
                let sent = [
                    vec![0x94, 0, 0],
                    vec![0xd8, subject, 0, value],
                    vec![0x98, 0, 0x07, 1],
                ];
                assert_eq!(headset.changed, sent);
                assert_eq!(connected(&mut headset, multipoint).unwrap(), on);
            }
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
        }
    }
}

/// A yes that the headset takes without dropping the connection.
#[test]
fn a_question_about_multipoint_gets_a_yes() {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::AskThis(0x07));
    let changed = switch_multipoint(&mut headset, false).unwrap();
    assert_eq!((changed.before, changed.after), (true, false));
    let sent = ["94 00 00", "d8 d2 00 01", "98 00 07 01"];
    assert_eq!(headset.changed, sent.map(unhex));
}

/// That it also disables LDAC, and the questions that the touch panel gets a yes to.
#[test]
fn other_questions_about_multipoint_get_no_answer() {
    for (recording, subject) in [(XM5.to_owned(), 0xd2), (with_names_swapped(), 0xd1)] {
        for (message, on) in [0x06, 0x0a, 0x0c]
            .into_iter()
            .flat_map(|message| [(message, false), (message, true)])
        {
            let now = [0xd7, subject, 0, u8::from(on)];
            let mut headset = FakeHeadset::new(&recording).with(&[0xd6, subject], Some(&now));
            let before = read_from(&mut headset).unwrap();
            headset.changes = Some(OnChange::AskThis(message));
            let error = format!("{:#}", switch_multipoint(&mut headset, on).unwrap_err());
            let (wanted, has) = if on { ("on", "off") } else { ("off", "on") };
            let expected = format!(
                "multipoint: the headset asks for a confirmation first (alert {message:02x}, type \
                 01), which earcup doesn't give: asked for {wanted}, but it has {has}"
            );
            assert_eq!(error, expected);
            let sent = [vec![0x94, 0, 0], vec![0xd8, subject, 0, u8::from(!on)]];
            assert_eq!(headset.changed, sent);
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
        }
    }
}

/// In case the headset asks nothing. The fake also fails the test if the number isn't multipoint's.
#[test]
fn switches_multipoint_whichever_number_it_has() {
    for (recording, sent) in [
        (XM5.to_owned(), ["d8 d2 00 01", "d8 d2 00 00"]),
        (with_names_swapped(), ["d8 d1 00 01", "d8 d1 00 00"]),
    ] {
        let before = read_from(&mut FakeHeadset::new(&recording)).unwrap();
        for on_change in [OnChange::Make, OnChange::MakeSilently] {
            let mut headset = FakeHeadset::new(&recording);
            (headset.changes, headset.chatty) = (Some(on_change), true);
            let changed = switch_multipoint(&mut headset, false).unwrap();
            assert_eq!((changed.before, changed.after), (true, false));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = [["Multipoint", "on", "off"].map(str::to_owned).into()];
            assert_eq!(differences(&before.replies, &after.replies), expected);

            switch_multipoint(&mut headset, true).unwrap();
            let [off, on] = sent;
            let sent = ["94 00 00", off, "94 00 00", on];
            assert_eq!(headset.changed, sent.map(unhex));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
        }
    }
}

#[test]
fn multipoint_needs_a_known_state_and_has_to_stick() {
    // The fake fails the test if any change is sent in the first three.
    let changed = switch_multipoint(&mut FakeHeadset::new(XM5), true).unwrap();
    assert_eq!((changed.before, changed.after), (true, true));

    let mut odd = FakeHeadset::new(XM5).with(&[0xd6, 0xd2], Some(&unhex("d7 d2 01 00")));
    let error = switch_multipoint(&mut odd, false).unwrap_err();
    assert!(format!("{error:#}").contains("d7 d2 01 00"), "{error:#}");

    // One letter less: another setting.
    let other = "d1 d2 00 01 11 4d 55 4c 54 49 50 4f 49 4e 54 5f 53 45 54 54 49 4e 00";
    let mut other = FakeHeadset::new(XM5).with(&[0xd0, 0xd2, 1], Some(&unhex(other)));
    let error = switch_multipoint(&mut other, false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("no setting for multipoint"), "{error}");

    for (on_change, expected) in [
        (
            OnChange::Ignore,
            "didn't keep the change: asked for off, but it has on",
        ),
        // Before any question.
        (OnChange::GoSilent, "may or may not have changed"),
    ] {
        let mut headset = FakeHeadset::new(XM5);
        headset.changes = Some(on_change);
        let error = format!("{:#}", switch_multipoint(&mut headset, false).unwrap_err());
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("nothing changed"), "{error}");
    }
}

fn switch_guidance(headset: &mut FakeHeadset, on: bool) -> anyhow::Result<Changed<bool>> {
    connected(headset, |session, functions| {
        set_voice_guidance(session, functions, on)
    })
}

#[test]
fn switches_voice_guidance_off_and_on() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            let changed = switch_guidance(&mut headset, false).unwrap();
            assert_eq!((changed.before, changed.after), (true, false));
            assert_eq!(headset.changed, [unhex("48 01 01")]);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");

            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = (
                "Voice guidance".to_owned(),
                "on".to_owned(),
                "off".to_owned(),
            );
            assert_eq!(differences(&before.replies, &after.replies), [expected]);

            switch_guidance(&mut headset, true).unwrap();
            assert_eq!(headset.changed[1..], [unhex("48 01 00")]);
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
        }
    }
}

/// The fake fails the test if any change is sent here.
#[test]
fn voice_guidance_is_not_sent_without_need_or_knowledge() {
    let changed = switch_guidance(&mut FakeHeadset::new(XM5), true).unwrap();
    assert_eq!((changed.before, changed.after), (true, true));

    for reply in ["47 01 02 01", "47 01 00"] {
        let mut odd = FakeHeadset::new(XM5).with(&GUIDANCE_GET, Some(&unhex(reply)));
        let error = switch_guidance(&mut odd, false).unwrap_err().to_string();
        assert!(error.starts_with("nothing changed: "), "{error}");
        assert!(error.contains(reply), "{error}");
    }

    // The function has to be in table 2: here 41 is in table 1 only.
    let recording = XM5.replace(" 41 25 50 ff ", " 15 25 50 ff ");
    let recording = recording.replace(" e2 0f ", " 41 0f ");
    let error = switch_guidance(&mut FakeHeadset::new(&recording), false).unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");
}

#[test]
fn voice_guidance_that_did_not_stick_or_changed_language_is_an_error() {
    for (on_change, has) in [
        (OnChange::Ignore, "on (language 01)"),
        (OnChange::MakeInAnotherLanguage, "off (language 02)"),
    ] {
        let mut headset = FakeHeadset::new(XM5);
        headset.changes = Some(on_change);
        let error = switch_guidance(&mut headset, false)
            .unwrap_err()
            .to_string();
        let expected = format!(
            "the headset didn't keep the change: asked for off (language 01), but it has {has}"
        );
        assert_eq!(error, expected);
    }
}

fn prioritise(
    headset: &mut FakeHeadset,
    priority: Priority,
) -> anyhow::Result<Changed<&'static str>> {
    connected(headset, |session, functions| {
        set_connection_priority(session, functions, priority)
    })
}

#[test]
fn changes_the_connection_priority_and_back() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            let changed = prioritise(&mut headset, Priority::StableConnection).unwrap();
            assert_eq!(
                (changed.before, changed.after),
                ("sound quality", "stable connection")
            );
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = ["Connection priority", "sound quality", "stable connection"];
            assert_eq!(
                differences(&before.replies, &after.replies),
                [expected.map(str::to_owned).into()]
            );

            prioritise(&mut headset, Priority::SoundQuality).unwrap();
            assert_eq!(headset.changed, [unhex("e8 00 01"), unhex("e8 00 00")]);
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
        }
    }
}

#[test]
fn the_connection_priority_needs_a_known_state_and_has_to_stick() {
    // The fake fails the test if any change is sent in these.
    let changed = prioritise(&mut FakeHeadset::new(XM5), Priority::SoundQuality).unwrap();
    assert_eq!(changed.before, changed.after);
    let mut odd = FakeHeadset::new(XM5).with(&[0xe6, 0x00], Some(&unhex("e7 00 05")));
    let error = prioritise(&mut odd, Priority::StableConnection).unwrap_err();
    assert!(error.to_string().contains("e7 00 05"), "{error}");
    // Without the function, and with those that have another message for it.
    for (old, new) in [
        (" e1 0d ", " 15 0d "),
        (" f4 14 ", " e3 14 "),
        (" f4 14 ", " e7 14 "),
    ] {
        let recording = XM5.replace(old, new);
        let mut other = FakeHeadset::new(&recording);
        let error = prioritise(&mut other, Priority::StableConnection).unwrap_err();
        assert!(error.to_string().contains("can't change"), "{error}");
    }

    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = prioritise(&mut headset, Priority::StableConnection).unwrap_err();
    let expected = "the headset didn't keep the change: asked for stable connection, but it has \
                    sound quality";
    assert_eq!(error.to_string(), expected);
}

/// About a disconnection, sound quality first, and the same with two devices connected.
#[test]
fn questions_about_the_connection_priority_get_no_answer() {
    for message in [0x00, 0x1c, 0x71] {
        let mut headset = FakeHeadset::new(XM5);
        headset.changes = Some(OnChange::AskThis(message));
        let error = prioritise(&mut headset, Priority::StableConnection).unwrap_err();
        let expected = format!("asks for a confirmation first (alert {message:02x}, type 01)");
        assert!(error.to_string().contains(&expected), "{error}");
        assert_eq!(headset.changed, [unhex("e8 00 01")]);
    }
}

/// A headset with these options for auto power off.
fn with_power_options(reply: &str) -> FakeHeadset {
    FakeHeadset::new(XM5).with(&[0x20, 0x05], Some(&unhex(reply)))
}

fn power_off(headset: &mut FakeHeadset, when: PowerOff) -> anyhow::Result<Changed<&'static str>> {
    connected(headset, |session, functions| {
        set_auto_power_off(session, functions, when)
    })
}

#[test]
fn changes_auto_power_off_and_back() {
    let before = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    for on_change in [OnChange::Make, OnChange::MakeSilently] {
        for chatty in [false, true] {
            let mut headset = FakeHeadset::new(XM5);
            (headset.changes, headset.chatty) = (Some(on_change), chatty);
            let changed = power_off(&mut headset, PowerOff::Never).unwrap();
            assert_eq!((changed.before, changed.after), ("when taken off", "never"));
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            let expected = ["Auto power off", "when taken off", "never"].map(str::to_owned);
            assert_eq!(
                differences(&before.replies, &after.replies),
                [expected.into()]
            );

            power_off(&mut headset, PowerOff::WhenTakenOff).unwrap();
            assert_eq!(
                headset.changed,
                [unhex("28 05 11 00"), unhex("28 05 10 00")]
            );
            headset.expected = 0;
            let after = read_from(&mut headset).unwrap();
            assert_eq!(differences(&before.replies, &after.replies), []);
            assert_eq!(headset.acks, headset.sent, "every message gets one ACK");
        }
    }
}

/// The fake fails the test if any change is sent here.
#[test]
fn auto_power_off_is_not_sent_without_need_or_knowledge() {
    let changed = power_off(&mut FakeHeadset::new(XM5), PowerOff::WhenTakenOff).unwrap();
    assert_eq!(changed.before, changed.after);

    let mut silent = FakeHeadset::new(XM5).with(&[0x20, 0x05], None);
    let error = power_off(&mut silent, PowerOff::Never).unwrap_err();
    assert!(error.to_string().contains("didn't tell"), "{error}");
    let mut without = with_power_options("21 05 02 10 04");
    let error = power_off(&mut without, PowerOff::Never).unwrap_err();
    let expected = "nothing changed: the headset can't switch itself off \"never\". It has when \
                    taken off, after 15 minutes";
    assert_eq!(error.to_string(), expected);
    let error = power_off(&mut with_power_options("21 05 03 10 11"), PowerOff::Never).unwrap_err();
    assert!(error.to_string().contains("21 05 03 10 11"), "{error}");

    for reply in ["27 05 12 00", "27 05 10 03"] {
        let mut odd = FakeHeadset::new(XM5).with(&[0x26, 0x05], Some(&unhex(reply)));
        let error = power_off(&mut odd, PowerOff::Never).unwrap_err();
        assert!(error.to_string().contains(reply), "{error}");
    }
    let recording = XM5.replace(" 25 21 ", " 15 21 ");
    let error = power_off(&mut FakeHeadset::new(&recording), PowerOff::Never).unwrap_err();
    assert!(error.to_string().contains("can't change"), "{error}");
}

#[test]
fn auto_power_off_that_did_not_stick_is_an_error() {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::Ignore);
    let error = power_off(&mut headset, PowerOff::Never).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("asked for never, but it has when taken off"),
        "{error}"
    );
}

/// The recording with other values for all settings that can be restored: noise cancelling off,
/// focus on voice, another level, all modes, Bright, and so on.
fn all_different() -> FakeHeadset {
    let mut headset = FakeHeadset::new(XM5);
    for (query, reply) in [
        ("66 17", "67 17 01 00 00 01 05"),
        ("66 30", "67 30 01"),
        ("56 00", "57 00 10 06 09 0a 0f 11 11 13"),
        ("e6 01", "e7 01 00"),
        ("e6 00", "e7 00 01"),
        ("f6 0c", "f7 0c 00 01"),
        ("fa 0c", "fb 0c 02 03"),
        ("f6 01", "f7 01 01"),
        ("26 05", "27 05 11 00"),
        ("f6 04", "f7 04 ff"),
        ("d6 d1", "d7 d1 00 01"),
        ("d6 d2", "d7 d2 00 01"),
        ("46 01", "47 01 01 01"),
    ] {
        headset = headset.with(&unhex(query), Some(&unhex(reply)));
    }
    headset.changes = Some(OnChange::AsMeasured);
    headset
}

/// Restores what `backup` has, over as many connections as it takes. Returns the plan, what came of
/// it, and the headset.
fn restored(backup: &Replies, mut headset: FakeHeadset) -> (Plan, Restored, FakeHeadset) {
    let now = read_from(&mut headset).unwrap();
    let plan = Plan::new(backup, &now.replies);
    let (restored, headset) = carried_out(&plan, headset);
    (plan, restored, headset)
}

/// Makes the changes of a plan. Returns what came of it, and the headset.
fn carried_out(plan: &Plan, headset: FakeHeadset) -> (Restored, FakeHeadset) {
    let shared = Shared(Rc::new(RefCell::new(headset)));
    let short = Duration::from_millis(20);
    let connect = || {
        {
            let mut headset = shared.0.borrow_mut();
            anyhow::ensure!(!headset.gone, "the headphones aren't connected");
            headset.reconnect();
        }
        let mut session = Session::new(shared.clone()).with_waits(short, short);
        let functions = identify(&mut session)?.functions;
        Ok((session, functions))
    };
    let patience = Patience {
        limit: Duration::from_millis(50),
        pause: Duration::from_millis(5),
    };
    let restored = restore(plan, patience, connect).unwrap();
    let mut headset = shared.0.take();
    headset.reconnect();
    (restored, headset)
}

fn labels(plan: &Plan) -> Vec<&str> {
    plan.changes.iter().map(|change| change.label).collect()
}

#[test]
fn restores_everything_and_back() {
    let original = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    let other = read_from(&mut all_different()).unwrap();

    let (plan, done, mut headset) = restored(&original.replies, all_different());
    assert_eq!(plan.skipped, []);
    let expected = [
        "Noise button",
        "DSEE",
        "Speak-to-Chat",
        "Speak-to-Chat options",
        "Pause when removed",
        "Auto power off",
        "Voice guidance",
        "Equaliser",
        "Noise control",
        "Touch panel",
        "Voice assistant",
        "Connection priority",
        "Multipoint",
    ];
    assert_eq!(labels(&plan), expected);
    assert!(plan.drops_connections() && plan.changes_codec());
    assert_eq!(done.done, plan.changes);
    assert!(done.failed.is_empty() && done.left.is_empty());
    let sent = [
        "68 30 02",
        "e8 01 01",
        "f8 0c 01 01",
        "fc 0c 00 03",
        "fc 0c 00 01",
        "f8 01 00",
        "28 05 10 00",
        "48 01 00",
        "58 00 a0 00",
        "58 00 a0 06 14 14 11 0a 0d 10",
        // Through ambient sound, one value at a time.
        "68 17 01 01 01 01 05",
        "68 17 01 01 01 01 14",
        "68 17 01 01 01 00 14",
        "68 17 01 01 00 00 14",
        "94 00 00",
        "d8 d1 00 00",
        "94 00 00",
        "f8 04 30",
        "e8 00 00",
        "94 00 00",
        "d8 d2 00 00",
        "98 00 07 01",
    ];
    assert_eq!(headset.changed, sent.map(unhex));
    let after = read_from(&mut headset).unwrap();
    assert_eq!(after.replies, original.replies);

    // The other way around the touch panel goes off, and takes the voice assistant with it.
    headset.reconnect();
    headset.changed.clear();
    let (plan, done, mut headset) = restored(&other.replies, headset);
    assert_eq!(plan.skipped, []);
    assert_eq!(labels(&plan).len(), 12);
    assert!(!labels(&plan).contains(&"Voice assistant"));
    assert_eq!(done.done, plan.changes);
    assert!(headset.changed.contains(&unhex("98 00 0a 01")));
    let after = read_from(&mut headset).unwrap();
    assert_eq!(differences(&other.replies, &after.replies), []);
}

#[test]
fn restores_only_what_differs() {
    let backup = read_from(&mut FakeHeadset::new(XM5)).unwrap().replies;
    let mut same = FakeHeadset::new(XM5).with(&[0x22, 0], Some(&[0x23, 0, 12, 1]));
    let now = read_from(&mut same).unwrap().replies;
    assert_eq!(Plan::new(&backup, &now), Plan::default());

    // Only the mode: no need for ambient sound.
    let mut off = FakeHeadset::new(XM5).with(&NOISE_GET, Some(&unhex("67 17 01 00 00 00 14")));
    off.changes = Some(OnChange::AsMeasured);
    let (plan, _, headset) = restored(&backup, off);
    assert_eq!(labels(&plan), ["Noise control"]);
    assert_eq!(headset.changed, [unhex("68 17 01 01 00 00 14")]);

    // Only one level.
    let one = unhex("57 00 a0 06 14 14 11 0a 0d 0f");
    let mut one = FakeHeadset::new(XM5).with(&EQ_GET, Some(&one));
    one.changes = Some(OnChange::AsMeasured);
    let (plan, _, headset) = restored(&backup, one);
    assert_eq!(labels(&plan), ["Equaliser"]);
    assert!(!plan.drops_connections() && !plan.changes_codec());
    assert_eq!(headset.changed, [unhex("58 00 a0 06 14 14 11 0a 0d 10")]);
}

#[test]
fn what_cant_be_restored_is_skipped_and_named() {
    let now = read_from(&mut FakeHeadset::new(XM5)).unwrap().replies;
    for (query, reply, label, reason) in [
        ("f6 0d", "f7 0d 02 01 00", "Quick access", "can't set it"),
        (
            "f6 04",
            "f7 04 31",
            "Voice assistant",
            "not Google Assistant",
        ),
        ("f6 04", "f7 04 ff", "Voice assistant", "not none"),
        ("f6 04", "f7 04 77", "Voice assistant", "f7 04 77"),
        (
            "46 01",
            "47 01 00 02",
            "Voice guidance language",
            "backup 02",
        ),
        ("26 05", "27 05 00 00", "Auto power off", "27 05 00 00"),
        ("e6 00", "e7 00 02", "Connection priority", "e7 00 02"),
        ("e6 01", "e7 01 07", "DSEE", "e7 01 07"),
        ("66 17", "67 17 01 01 02 00 14", "Noise control", "67 17"),
        ("56 00", "57 00 a0 06 14 14", "Equaliser", "57 00 a0"),
        ("d6 d2", "d7 d2 01 00", "Multipoint", "(01 00)"),
    ] {
        let mut other = FakeHeadset::new(XM5).with(&unhex(query), Some(&unhex(reply)));
        let backup = read_from(&mut other).unwrap().replies;
        let plan = Plan::new(&backup, &now);
        assert_eq!(plan.changes, [], "{reply}");
        let [skipped] = &plan.skipped[..] else {
            panic!("{reply}: {plan:?}");
        };
        assert_eq!(skipped.label, label, "{reply}");
        assert!(
            skipped.reason.contains(reason),
            "{reply}: {}",
            skipped.reason
        );
    }

    // A setting that this headset doesn't have, and one that the backup doesn't.
    let mut less = now.clone();
    less.remove("dsee");
    let plan = Plan::new(&now, &less);
    assert_eq!((plan.changes.len(), plan.skipped.len()), (0, 1));
    assert_eq!(plan.skipped[0].label, "DSEE");
    assert_eq!(Plan::new(&less, &now), Plan::default());
}

/// General settings are compared by name, so other numbers change nothing.
#[test]
fn a_backup_with_other_numbers_restores_by_name() {
    let backup = read_from(&mut FakeHeadset::new(XM5)).unwrap().replies;
    let swapped = || {
        let mut headset = FakeHeadset::new(&with_names_swapped());
        headset.changes = Some(OnChange::AsMeasured);
        headset
    };
    let now = read_from(&mut swapped()).unwrap().replies;
    assert_eq!(Plan::new(&backup, &now), Plan::default());

    let off = swapped().with(&[0xd6, 0xd1], Some(&unhex("d7 d1 00 01")));
    let (plan, _, headset) = restored(&backup, off);
    assert_eq!(labels(&plan), ["Multipoint"]);
    let sent = ["94 00 00", "d8 d1 00 00", "98 00 07 01"];
    assert_eq!(headset.changed, sent.map(unhex));
}

#[test]
fn one_failure_does_not_stop_the_rest() {
    let backup = read_from(&mut FakeHeadset::new(XM5)).unwrap().replies;
    for refuse in [[0xe8, 0x01], [0xd8, 0xd2]] {
        let mut headset = all_different();
        headset.refuse = Some(refuse);
        let (plan, done, _) = restored(&backup, headset);
        assert_eq!(done.done.len(), plan.changes.len() - 1);
        assert!(done.left.is_empty());
        let [(change, error)] = &done.failed[..] else {
            panic!("{:?}", done.failed);
        };
        let label = if refuse[0] == 0xe8 {
            "DSEE"
        } else {
            "Multipoint"
        };
        assert_eq!(change.label, label);
        let error = format!("{error:#}");
        assert!(error.contains("didn't keep the change"), "{error}");
    }

    // The headphones don't stay in ambient sound mode if the level fails.
    let mut backup = backup;
    backup.insert(
        "noise_control".to_owned(),
        Bytes(unhex("67 17 01 01 00 00 00")),
    );
    let (_, done, headset) = restored(&backup, all_different());
    assert_eq!(done.failed.len(), 1);
    let error = format!("{:#}", done.failed[0].1);
    assert!(error.contains("not 1 to 20"), "{error}");
    let mut modes = headset
        .changed
        .iter()
        .filter(|c| c.starts_with(&[0x68, 0x17]));
    assert_eq!(modes.next_back(), Some(&unhex("68 17 01 01 00 01 05")));
}

#[test]
fn a_lost_connection_stops_the_restore() {
    let backup = read_from(&mut FakeHeadset::new(XM5)).unwrap().replies;
    for (last, label, done, left) in [
        ([0xf8, 0x0c], "Speak-to-Chat", 2, 10),
        ([0xe8, 0x00], "Connection priority", 11, 1),
        ([0xd8, 0xd2], "Multipoint", 12, 0),
    ] {
        let mut headset = all_different();
        headset.leave_at = Some(last);
        let (_, result, headset) = restored(&backup, headset);
        assert_eq!((result.done.len(), result.left.len()), (done, left));
        assert_eq!(result.failed.len(), 1);
        assert_eq!(result.failed[0].0.label, label);
        let error = format!("{:#}", result.failed[0].1);
        assert!(error.contains("may or may not have changed"), "{error}");
        assert!(headset.changed.last().unwrap().starts_with(&last));
    }
}

fn status_of(headset: &mut FakeHeadset) -> (Status, Readout) {
    headset.reconnect();
    let short = Duration::from_millis(20);
    let mut session = Session::new(headset).with_waits(short, short);
    Status::read(&mut session, "AA:BB:CC:DD:EE:FF".to_owned()).unwrap()
}

fn options_of(headset: &mut FakeHeadset) -> Value {
    serde_json::to_value(status_of(headset).0.options).unwrap()
}

#[test]
fn the_status_says_what_can_be_chosen() {
    let (status, readout) = status_of(&mut FakeHeadset::new(XM5));
    assert!(
        !readout.replies.contains_key("auto_power_off_options"),
        "it isn't a setting"
    );
    let status = serde_json::to_value(status).unwrap();
    assert_eq!(status["device"], "AA:BB:CC:DD:EE:FF");
    assert_eq!(status["model"], "WH-1000XM5");
    assert_eq!(status["unanswered"], json!([]));
    let range = json!({"min": -10, "max": 10});
    let band = |hz: u16| json!({"hz": hz, "min": -10, "max": 10});
    let expected = json!({
        "noise_control": {
            "mode": ["noise cancelling", "ambient sound", "off"],
            "ambient_level": {"min": 1, "max": 20},
            "focus_on_voice": [true, false],
        },
        "noise_button": [
            "noise cancelling, ambient sound, off",
            "noise cancelling, ambient sound",
            "noise cancelling, off",
            "ambient sound, off",
        ],
        "equalizer": {
            "preset": [
                "Off", "Bright", "Excited", "Mellow", "Relaxed", "Vocal", "Treble Boost",
                "Bass Boost", "Speech", "Manual", "Custom 1", "Custom 2",
            ],
            "presets_with_levels": ["Manual", "Custom 1", "Custom 2"],
            "clear_bass": range,
            "bands": [band(400), band(1000), band(2500), band(6300), band(16000)],
        },
        "dsee": [true, false],
        "connection_priority": ["sound quality", "stable connection"],
        "speak_to_chat": {
            "on": [true, false],
            "sensitivity": ["auto", "high", "low"],
            "timeout": ["short", "standard", "long", "never"],
        },
        "touch_panel": [true, false],
        "multipoint": [true, false],
        "pause_when_removed": [true, false],
        "auto_power_off": ["when taken off", "never"],
        "voice_assistant": ["the phone's own"],
        "voice_guidance": [true, false],
    });
    assert_eq!(status["options"], expected);
    // Every setting that can be changed is shown, under the same name.
    for name in expected.as_object().unwrap().keys() {
        assert!(status["settings"].get(name).is_some(), "{name}");
    }
}

/// What earcup can't change isn't offered: values it doesn't know, and other messages.
#[test]
fn what_cant_be_changed_is_not_offered() {
    for (query, reply, name) in [
        ("66 17", "67 17 01 01 02 00 14", "noise_control"),
        ("66 30", "67 30 09", "noise_button"),
        ("56 00", "57 00 a0 06 14 14", "equalizer"),
        ("e6 01", "e7 01 07", "dsee"),
        ("e6 00", "e7 00 07", "connection_priority"),
        ("f6 0c", "f7 0c 07 01", "speak_to_chat"),
        ("d6 d1", "d7 d1 01 00", "touch_panel"),
        ("d6 d2", "d7 d2 00 07", "multipoint"),
        ("f6 01", "f7 01 07", "pause_when_removed"),
        ("26 05", "27 05 10 03", "auto_power_off"),
        ("f6 04", "f7 04 77", "voice_assistant"),
        ("46 01", "47 01 07 01", "voice_guidance"),
    ] {
        let mut odd = FakeHeadset::new(XM5).with(&unhex(query), Some(&unhex(reply)));
        let options = options_of(&mut odd);
        assert_eq!(options.as_object().unwrap().len(), 11, "{reply}");
        assert!(options.get(name).is_none(), "{reply}");
    }

    let mut odd = FakeHeadset::new(XM5).with(&[0xfa, 0x0c], Some(&unhex("fb 0c 07 01")));
    assert_eq!(
        options_of(&mut odd)["speak_to_chat"],
        json!({"on": [true, false]})
    );

    // Only what the headset lists, and nothing if it doesn't say.
    let mut fewer = with_power_options("21 05 02 10 04");
    assert_eq!(
        options_of(&mut fewer)["auto_power_off"],
        json!(["when taken off"])
    );
    let mut silent = FakeHeadset::new(XM5).with(&[0x20, 0x05], None);
    let (status, _) = status_of(&mut silent);
    assert_eq!(status.unanswered, ["auto_power_off_options"]);
    assert_eq!(status.options.auto_power_off, [""; 0]);

    // The WH-1000XM6's noise control.
    let recording = XM5.replace(" 6b 06 ", " 6d 06 ");
    let options = options_of(&mut FakeHeadset::new(&recording));
    assert!(options.get("noise_control").is_none());
}

/// The plan for a request, from what the headset has now.
fn plan_for(request: &Value, headset: &mut FakeHeadset) -> anyhow::Result<Plan> {
    let (status, now) = status_of(headset);
    Request::parse(&request.to_string())?.plan(&now.replies, &status.options)
}

/// Applies a request. Returns the report without the status, and the headset.
fn applied(request: &Value, mut headset: FakeHeadset) -> (Value, FakeHeadset) {
    let (before, _) = status_of(&mut headset);
    let plan = plan_for(request, &mut headset).unwrap();
    let (done, headset) = carried_out(&plan, headset);
    let report = report(&done, &before.settings, None, None).unwrap();
    (report, headset)
}

fn as_measured() -> FakeHeadset {
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::AsMeasured);
    headset
}

#[test]
fn applies_several_changes_in_the_right_order() {
    // Written in another order than they are made in.
    let request = json!({
        "multipoint": false,
        "connection_priority": "stable connection",
        "touch_panel": false,
        "noise_control": {"mode": "ambient sound", "ambient_level": 12, "focus_on_voice": true},
        "equalizer": {"clear_bass": -2, "bands": [{"hz": 400, "level": 3}]},
        "voice_guidance": false,
        "auto_power_off": "never",
        "pause_when_removed": false,
        "speak_to_chat": {"timeout": "long", "on": true},
        "dsee": false,
        "noise_button": "ambient sound, off",
    });
    let (report, mut headset) = applied(&request, as_measured());
    let sent = [
        "68 30 04",
        "e8 01 00",
        "f8 0c 00 01",
        "fc 0c 00 02",
        "f8 01 01",
        "28 05 11 00",
        "48 01 01",
        "58 00 a0 06 08 0d 11 0a 0d 10",
        "68 17 01 01 01 00 14",
        "68 17 01 01 01 00 0c",
        "68 17 01 01 01 01 0c",
        "94 00 00",
        "d8 d1 00 01",
        "98 00 0a 01",
        "e8 00 01",
        "94 00 00",
        "d8 d2 00 01",
        "98 00 07 01",
    ];
    assert_eq!(headset.changed, sent.map(unhex));
    let expected = json!([
        {
            "setting": "noise_button",
            "before": "noise cancelling, ambient sound",
            "after": "ambient sound, off",
        },
        {"setting": "dsee", "before": true, "after": false},
        {"setting": "speak_to_chat", "before": {"on": false}, "after": {"on": true}},
        {
            "setting": "speak_to_chat",
            "before": {"timeout": "standard"},
            "after": {"timeout": "long"},
        },
        {"setting": "pause_when_removed", "before": true, "after": false},
        {"setting": "auto_power_off", "before": "when taken off", "after": "never"},
        {"setting": "voice_guidance", "before": true, "after": false},
        {
            "setting": "equalizer",
            "before": {
                "preset": "Manual", "clear_bass": 10, "bands": [{"hz": 400, "level": 10}],
            },
            "after": {
                "preset": "Manual", "clear_bass": -2, "bands": [{"hz": 400, "level": 3}],
            },
        },
        {
            "setting": "noise_control",
            "before": {
                "mode": "noise cancelling", "ambient_level": 20, "focus_on_voice": false,
            },
            "after": {"mode": "ambient sound", "ambient_level": 12, "focus_on_voice": true},
        },
        {"setting": "touch_panel", "before": true, "after": false},
        {
            "setting": "connection_priority",
            "before": "sound quality",
            "after": "stable connection",
        },
        {"setting": "multipoint", "before": true, "after": false},
    ]);
    assert_eq!(report["applied"], expected);
    for none in ["failed", "not_tried"] {
        assert_eq!(report[none], json!([]));
    }
    for none in ["backup", "status"] {
        assert_eq!(report[none], Value::Null);
    }

    // Asking for the same again changes nothing.
    assert_eq!(plan_for(&request, &mut headset).unwrap(), Plan::default());
}

#[test]
fn a_preset_and_its_levels_are_applied_together() {
    let request = json!({"equalizer": {"preset": "Bright"}});
    let (report, headset) = applied(&request, as_measured());
    assert_eq!(headset.changed, [unhex("58 00 10 00")]);
    let expected = json!([{
        "setting": "equalizer", "before": {"preset": "Manual"}, "after": {"preset": "Bright"},
    }]);
    assert_eq!(report["applied"], expected);

    // The other levels stay as Manual had them, not as Bright has them.
    let mut headset = headset;
    headset.changed.clear();
    let request = json!({
        "equalizer": {"preset": "Manual", "bands": [{"hz": 1000, "level": -10}]}
    });
    let (_, headset) = applied(&request, headset);
    let sent = ["58 00 a0 00", "58 00 a0 06 14 14 00 0a 0d 10"];
    assert_eq!(headset.changed, sent.map(unhex));
}

#[test]
fn the_voice_assistant_comes_back_with_the_touch_panel() {
    let mut headset = all_different();
    headset.changed.clear();
    let request = json!({"voice_assistant": "the phone's own", "touch_panel": true});
    let (_, headset) = applied(&request, headset);
    let sent = ["94 00 00", "d8 d1 00 00", "94 00 00", "f8 04 30"];
    assert_eq!(headset.changed, sent.map(unhex));
}

/// Whatever the status says can be asked for, and is no change.
#[test]
fn the_settings_can_be_sent_back_as_they_are() {
    for mut headset in [FakeHeadset::new(XM5), all_different()] {
        let (status, _) = status_of(&mut headset);
        let mut settings = serde_json::to_value(status.settings).unwrap();
        for state in ["battery", "codec"] {
            settings.as_object_mut().unwrap().remove(state);
        }
        assert_eq!(settings.as_object().unwrap().len(), 12);
        assert_eq!(plan_for(&settings, &mut headset).unwrap(), Plan::default());
    }
}

#[test]
fn a_request_with_a_mistake_is_refused_whole() {
    let level = |mode: &str| json!({"noise_control": {"mode": mode, "ambient_level": 5}});
    let bands = |bands: Value| json!({"equalizer": {"bands": bands}});
    for (mistake, reason) in [
        (json!({"factory_reset": true}), "unknown field"),
        (json!({"battery": {"percent": 100}}), "unknown field"),
        (json!({"noise_control": {"level": 3}}), "unknown field"),
        (json!({"dsee": null}), "null"),
        (json!({"dsee": "on"}), "expected a boolean"),
        (json!({"noise_button": "off"}), "unknown variant"),
        (
            json!({"noise_control": {"mode": "loud"}}),
            "unknown variant",
        ),
        (json!([true]), "earcup can't work with this JSON"),
        (
            json!({"noise_control": {"ambient_level": 5}}),
            "the mode would be noise cancelling",
        ),
        (level("off"), "the mode would be off"),
        (
            json!({"noise_control": {"focus_on_voice": true}}),
            "only be set in ambient sound mode",
        ),
        (
            json!({"noise_control": {"mode": "ambient sound", "ambient_level": 0}}),
            "from 1 to 20",
        ),
        (
            json!({"noise_control": {"mode": "ambient sound", "ambient_level": 21}}),
            "from 1 to 20",
        ),
        (
            json!({"equalizer": {"preset": "Rock"}}),
            "can't be \"Rock\". It can be \"Off\", \"Bright\"",
        ),
        (
            json!({"equalizer": {"preset": "Bright", "clear_bass": 1}}),
            "the levels of Bright are fixed",
        ),
        (bands(json!([{"hz": 500, "level": 1}])), "no band 500 Hz"),
        (bands(json!([{"hz": 400, "level": 11}])), "from -10 to 10"),
        (
            bands(json!([{"hz": 400, "level": 1}, {"hz": 400, "level": 2}])),
            "given twice",
        ),
        (json!({"connection_priority": "low latency"}), "can't be"),
        (json!({"auto_power_off": "after 1 hour"}), "can't be"),
        (json!({"voice_assistant": "Google Assistant"}), "can't be"),
        (
            json!({"voice_assistant": "the phone's own", "touch_panel": false}),
            "needs the touch panel",
        ),
    ] {
        // Next to something that's fine.
        let mut request = mistake.clone();
        if let Some(request) = request.as_object_mut() {
            request.insert("multipoint".to_owned(), json!(false));
        }
        let error = plan_for(&request, &mut FakeHeadset::new(XM5)).unwrap_err();
        assert_eq!(kind(&error), Kind::Invalid, "{mistake}");
        let error = error.to_string();
        assert!(error.starts_with("nothing changed: "), "{error}");
        assert!(error.contains(reason), "{mistake}: {error}");
    }

    for text in ["", "{", "{\"dsee\": true, \"dsee\": false}", "{} {}"] {
        let error = Request::parse(text).unwrap_err();
        assert_eq!(kind(&error), Kind::Invalid, "{text}");
    }

    // The voice assistant while the touch panel is off and stays off.
    let request = json!({"voice_assistant": "the phone's own"});
    let error = plan_for(&request, &mut all_different()).unwrap_err();
    assert!(error.to_string().contains("needs the touch panel"));

    // What this headset doesn't have.
    let recording = XM5.replace(" e2 0f ", " 15 0f ");
    let error = plan_for(&json!({"dsee": false}), &mut FakeHeadset::new(&recording)).unwrap_err();
    assert!(error.to_string().contains("can't change dsee"), "{error}");
}

#[test]
fn the_report_says_what_went_wrong() {
    let request = json!({
        "dsee": false,
        "speak_to_chat": {"on": true},
        "pause_when_removed": false,
        "multipoint": false,
    });
    let failures = |report: &Value| -> Vec<(String, String)> {
        let failed = report["failed"].as_array().unwrap().iter();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        failed
            .map(|f| (text(&f["setting"]), text(&f["error"]["kind"])))
            .collect()
    };
    let settings = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap().iter();
        list.map(|c| c["setting"].as_str().unwrap().to_owned())
            .collect()
    };
    let is = |setting: &str, kind: &str| vec![(setting.to_owned(), kind.to_owned())];

    // One that doesn't stick doesn't stop the others.
    let mut headset = as_measured();
    headset.refuse = Some([0xe8, 0x01]);
    let (report, _) = applied(&request, headset);
    assert_eq!(failures(&report), is("dsee", "not_kept"));
    assert_eq!(
        report["failed"][0]["error"]["message"],
        "the headset didn't keep the change: asked for off, but it has on"
    );
    assert_eq!(
        (
            &report["failed"][0]["before"],
            &report["failed"][0]["wanted"]
        ),
        (&json!(true), &json!(false))
    );
    let others = ["speak_to_chat", "pause_when_removed", "multipoint"];
    assert_eq!(settings(&report["applied"]), others);

    // A lost connection does.
    let mut headset = as_measured();
    headset.leave_at = Some([0xf8, 0x0c]);
    let (report, _) = applied(&request, headset);
    assert_eq!(settings(&report["applied"]), ["dsee"]);
    assert_eq!(failures(&report), is("speak_to_chat", "unsure"));
    let left = json!([
        {"setting": "pause_when_removed", "before": true, "wanted": false},
        {"setting": "multipoint", "before": true, "wanted": false},
    ]);
    assert_eq!(report["not_tried"], left);

    // Also when it stays away after a yes.
    let mut headset = as_measured();
    headset.leave_at = Some([0xd8, 0xd2]);
    let (report, _) = applied(&json!({"multipoint": false}), headset);
    assert_eq!(failures(&report), is("multipoint", "unsure"));

    // A question that earcup doesn't answer.
    let mut headset = FakeHeadset::new(XM5);
    headset.changes = Some(OnChange::AskThis(0x06));
    let (report, _) = applied(&json!({"dsee": false}), headset);
    assert_eq!(failures(&report), is("dsee", "question"));

    // One that was changed to an unknown value since: nothing is sent.
    let mut headset = as_measured();
    let plan = plan_for(&json!({"dsee": false}), &mut headset).unwrap();
    let headset = headset.with(&[0xe6, 0x01], Some(&[0xe7, 0x01, 7]));
    let (done, headset) = carried_out(&plan, headset);
    assert_eq!(kind_of_change(&done.failed[0].1), Kind::NotSent);
    assert_eq!(headset.changed, [[0; 0]; 0]);
}

#[test]
fn errors_have_a_kind() {
    let mut silent = FakeHeadset::new(XM5);
    silent.lose = usize::MAX;
    let error = read_from(&mut silent).unwrap_err();
    assert_eq!(kind(&error), Kind::ConnectionLost);

    let mut closed = FakeHeadset::new(XM5);
    closed.closed = true;
    let error = read_from(&mut closed).unwrap_err();
    assert_eq!(kind(&error), Kind::ConnectionLost);

    let mut older = FakeHeadset::new(XM5).with(&[0, 0], Some(&[1, 0, 0x70, 0]));
    let error = read_from(&mut older).unwrap_err();
    assert_eq!(kind(&error), Kind::Unsupported);

    let directory = TestDir::new("kinds");
    let error = latest(&directory.0, "WH-1000XM5").unwrap_err();
    assert_eq!(kind(&error), Kind::NoBackup);
}

/// The tests of the KDE page use this file, so it has to be what earcup really prints.
#[test]
fn the_page_is_tested_with_a_real_status() {
    let (status, _) = status_of(&mut FakeHeadset::new(XM5));
    let file: Value = serde_json::from_str(include_str!("../kde/tests/status.json")).unwrap();
    assert_eq!(serde_json::to_value(status).unwrap(), file);
}

/// What `earcup restore --dry-run --json` prints, with everything different.
#[test]
fn the_page_is_tested_with_a_real_preview() {
    let original = read_from(&mut FakeHeadset::new(XM5)).unwrap();
    let mut backup = Backup::new(&original, SystemTime::UNIX_EPOCH).unwrap();
    backup.created = "2026-12-30T12:31:42Z".to_owned();
    let now = read_from(&mut all_different()).unwrap();
    let plan = Plan::new(&backup.replies, &now.replies);
    let preview = plan.preview(Path::new("/backups/one.json"), &backup);
    let file: Value = serde_json::from_str(include_str!("../kde/tests/restore.json")).unwrap();
    assert_eq!(preview, file, "{preview:#}");
}
