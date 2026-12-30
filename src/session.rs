//! One message at a time: send a query, wait for its ACK, then for the reply. Or send a change,
//! wait for its ACK, then for the headset to announce it.
//!
//! The sender's sequence number is 0 or 1. The receiver acknowledges with the other one, which
//! is also the number of the sender's next message.

use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::change::Change;
use crate::failure::{Failure, Kind};
use crate::frame::{ACK, Decoder, Frame};
use crate::query::{Query, Table};

/// A connection to the headset. `receive` fails with `TimedOut` or `WouldBlock` when nothing
/// came in time, and returns 0 when the headset closed the connection.
pub trait Link {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize>;
}

/// A question from the headset about a change, `99 00 <message> <type>`. It keeps the old value
/// until it's answered. [`Change::answer_to`] has the few that earcup answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alert {
    pub message: u8,
    /// 1 if it wants a yes or no.
    pub kind: u8,
}

impl Alert {
    pub(crate) const TOUCH_PANEL_OFF: Self = Self {
        message: 0x0a,
        kind: 1,
    };
    pub(crate) const TOUCH_PANEL_ON: Self = Self {
        message: 0x0c,
        kind: 1,
    };
    /// Multipoint, on or off: the headset will drop all its connections.
    pub(crate) const MULTIPOINT: Self = Self {
        message: 0x07,
        kind: 1,
    };

    fn read(frame: &Frame) -> Option<Self> {
        match frame.payload[..] {
            [0x99, 0x00, message, kind] if frame.kind == Table::One as u8 => {
                Some(Self { message, kind })
            }
            _ => None,
        }
    }
}

/// What the headset said about a change so far.
#[derive(Default)]
struct Heard {
    announced: bool,
    alert: Option<Alert>,
}

impl Heard {
    fn take(&mut self, change: &Change, frame: &Frame) {
        self.announced |= change.is_announced_by(frame.kind, &frame.payload);
        self.alert = self.alert.or(Alert::read(frame));
    }

    fn answer(&self, change: &Change) -> Option<Change> {
        self.alert.and_then(|alert| change.answer_to(alert))
    }
}

fn lost(message: &str) -> Failure {
    Failure::new(Kind::ConnectionLost, message)
}

/// How often a message is sent when no ACK comes.
const SENDS: usize = 3;

pub struct Session<L> {
    link: L,
    decoder: Decoder,
    seq: u8,
    ack_wait: Duration,
    reply_wait: Duration,
    trace: bool,
    /// Whether the last change got as far as a yes to the headset's question.
    said_yes: bool,
}

impl<L: Link> Session<L> {
    pub fn new(link: L) -> Self {
        Self {
            link,
            decoder: Decoder::default(),
            seq: 0,
            ack_wait: Duration::from_secs(1),
            reply_wait: Duration::from_secs(2),
            trace: false,
            said_yes: false,
        }
    }

    #[must_use]
    pub fn with_waits(mut self, ack: Duration, reply: Duration) -> Self {
        (self.ack_wait, self.reply_wait) = (ack, reply);
        self
    }

    /// Print every message on stderr.
    #[must_use]
    pub fn with_trace(mut self, trace: bool) -> Self {
        self.trace = trace;
        self
    }

    /// Asks one question. `None` means the headset took it but didn't answer, which is what it
    /// does with a question about something it doesn't have.
    pub fn ask(&mut self, query: &Query) -> Result<Option<Vec<u8>>> {
        let request = Frame {
            kind: query.table() as u8,
            seq: self.seq,
            payload: query.payload().to_vec(),
        };
        let expected = 1 - self.seq;
        let mut acknowledged = false;
        let mut reply = None;

        for _ in 0..SENDS {
            self.send(&request)?;
            let until = Instant::now() + self.ack_wait;
            while !acknowledged && let Some(frame) = self.next(until)? {
                if frame.kind == ACK {
                    acknowledged = frame.seq == expected;
                } else if query.is_answered_by(frame.kind, &frame.payload) {
                    reply = Some(frame.payload);
                }
            }
            if acknowledged || reply.is_some() {
                break;
            }
        }
        if !acknowledged && reply.is_none() {
            bail!(lost("the headset doesn't respond"));
        }
        self.seq = expected;

        let until = Instant::now() + self.reply_wait;
        while reply.is_none()
            && let Some(frame) = self.next(until)?
        {
            if query.is_answered_by(frame.kind, &frame.payload) {
                reply = Some(frame.payload);
            }
        }
        Ok(reply)
    }

    /// Sends a change. It is taken once the headset acknowledged it, but only reading the
    /// setting again tells whether it was made. The WH-1000XM5 announces it right after the
    /// ACK (but not the levels of the equaliser), so this waits for that, or until the time is up.
    ///
    /// Says yes, once, if the headset asks a question that belongs to the change. Returns the
    /// question that is left unanswered, if any.
    pub fn change(&mut self, change: &Change) -> Result<Option<Alert>> {
        self.said_yes = false;
        let mut heard = Heard::default();
        self.deliver(change, change, &mut heard)?;
        if let Some(answer) = heard.answer(change) {
            heard.alert = None;
            self.said_yes = true;
            self.deliver(&answer, change, &mut heard)?;
        }
        Ok(heard.alert)
    }

    /// Whether the last change got as far as a yes. The headset may have been asking whether it
    /// can drop its connections, so an error after that doesn't mean that the change failed.
    pub(crate) const fn said_yes(&self) -> bool {
        self.said_yes
    }

    /// Sends a message, and listens until `change` is announced, there is a question to answer,
    /// or the time is up.
    fn deliver(&mut self, message: &Change, change: &Change, heard: &mut Heard) -> Result<()> {
        let request = Frame {
            kind: message.table() as u8,
            seq: self.seq,
            payload: message.payload().to_vec(),
        };
        let expected = 1 - self.seq;
        let mut acknowledged = false;

        // Sending it again is harmless: it says what the setting is to be, not a step.
        for _ in 0..SENDS {
            self.send(&request)?;
            let until = Instant::now() + self.ack_wait;
            while !acknowledged && let Some(frame) = self.next(until)? {
                acknowledged = frame.kind == ACK && frame.seq == expected;
                heard.take(change, &frame);
            }
            if acknowledged {
                break;
            }
        }
        if !acknowledged {
            bail!(lost("the headset doesn't respond"));
        }
        self.seq = expected;

        let until = Instant::now() + self.reply_wait;
        while !heard.announced
            && heard.answer(change).is_none()
            && let Some(frame) = self.next(until)?
        {
            heard.take(change, &frame);
        }
        Ok(())
    }

    fn send(&mut self, frame: &Frame) -> Result<()> {
        self.log('>', frame);
        let sent = self.link.send(&frame.encode());
        sent.context(lost("lost the connection to the headset"))
    }

    /// The next message, acknowledged if it needs to be, or `None` when the time is up.
    fn next(&mut self, until: Instant) -> Result<Option<Frame>> {
        loop {
            if let Some(frame) = self.decoder.next_frame() {
                self.log('<', &frame);
                if frame.kind != ACK {
                    self.send(&Frame {
                        kind: ACK,
                        seq: 1 - (frame.seq & 1),
                        payload: Vec::new(),
                    })?;
                }
                return Ok(Some(frame));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let mut buffer = [0; 1024];
            match self.link.receive(&mut buffer, left) {
                Ok(0) => bail!(lost("the headset closed the connection")),
                Ok(n) => self.decoder.push(&buffer[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e).context(lost("lost the connection to the headset")),
            }
        }
    }

    fn log(&self, direction: char, frame: &Frame) {
        if self.trace {
            let payload = crate::readout::to_hex(&frame.payload);
            crate::note!("{direction} {:02x} {} {payload}", frame.kind, frame.seq);
        }
    }
}
