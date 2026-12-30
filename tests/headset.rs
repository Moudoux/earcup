//! Runs earcup against a fake headset that answers with recorded replies. The fake speaks the
//! real framing, and fails the test when it gets anything but a known GET.

use std::collections::VecDeque;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use earcup::backup::{Backup, differences, latest};
use earcup::frame::{ACK, Decoder, Frame};
use earcup::readout::{Bytes, Readout, Replies, read};
use earcup::session::{Link, Session};
use earcup::settings::{Settings, rows};

const XM5: &str = include_str!("data/wh-1000xm5-2.3.1.txt");

/// Even command numbers ask or set; these are the ones that ask (see `ProtocolV2T1.hpp`).
const GETS: [u8; 17] = [
    0x00, 0x04, 0x06, 0x12, 0x22, 0x26, 0x46, 0x50, 0x56, 0x5a, 0x66, 0xd0, 0xd6, 0xe6, 0xf6, 0xfa,
    0x02,
];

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
    acks: usize,
    sent: usize,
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

    fn say(&mut self, kind: u8, payload: &[u8]) {
        self.post(kind, self.seq, payload);
        self.seq = 1 - self.seq;
        self.sent += 1;
    }
}

impl Link for &mut FakeHeadset {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.decoder.push(bytes);
        while let Some(frame) = self.decoder.next_frame() {
            if frame.kind == ACK {
                self.acks += 1;
                continue;
            }
            assert!(GETS.contains(&frame.payload[0]), "not a GET: {frame:02x?}");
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

#[test]
fn settings_are_found_by_name_not_by_number() {
    let recording = XM5.replace("d0 d1 01 | d1 d1", "swap | d1 d1");
    let recording = recording.replace("d0 d2 01 | d1 d2", "d0 d1 01 | d1 d1");
    let recording = recording.replace("swap | d1 d1", "d0 d2 01 | d1 d2");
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
        ("ambient sound", Some(true))
    );
    let off = decode("67 19 01 00 01 01 05 00 00");
    assert_eq!(
        (off.mode, off.ambient_level, off.focus_on_voice),
        ("off", 5, true)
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
        (&*eq.preset, eq.clear_bass, eq.bands.len()),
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
