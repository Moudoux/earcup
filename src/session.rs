//! One message at a time: send a query, wait for its ACK, then for the reply. Or send a change,
//! wait for its ACK, then for the headset to announce it.
//!
//! The sender's sequence number is 0 or 1. The receiver acknowledges with the other one, which
//! is also the number of the sender's next message.

use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::change::Change;
use crate::frame::{ACK, Decoder, Frame};
use crate::query::Query;

/// A connection to the headset. `receive` fails with `TimedOut` or `WouldBlock` when nothing
/// came in time, and returns 0 when the headset closed the connection.
pub trait Link {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize>;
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
            bail!("the headset doesn't respond");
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
    pub fn change(&mut self, change: &Change) -> Result<()> {
        let request = Frame {
            kind: change.table() as u8,
            seq: self.seq,
            payload: change.payload().to_vec(),
        };
        let expected = 1 - self.seq;
        let mut acknowledged = false;
        let mut announced = false;

        // Sending it again is harmless: it says what the setting is to be, not a step.
        for _ in 0..SENDS {
            self.send(&request)?;
            let until = Instant::now() + self.ack_wait;
            while !acknowledged && let Some(frame) = self.next(until)? {
                acknowledged = frame.kind == ACK && frame.seq == expected;
                announced |= change.is_announced_by(frame.kind, &frame.payload);
            }
            if acknowledged {
                break;
            }
        }
        if !acknowledged {
            bail!("the headset doesn't respond");
        }
        self.seq = expected;

        let until = Instant::now() + self.reply_wait;
        while !announced && let Some(frame) = self.next(until)? {
            announced = change.is_announced_by(frame.kind, &frame.payload);
        }
        Ok(())
    }

    fn send(&mut self, frame: &Frame) -> Result<()> {
        self.log('>', frame);
        let sent = self.link.send(&frame.encode());
        sent.context("lost the connection to the headset")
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
                Ok(0) => bail!("the headset closed the connection"),
                Ok(n) => self.decoder.push(&buffer[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e).context("lost the connection to the headset"),
            }
        }
    }

    fn log(&self, direction: char, frame: &Frame) {
        if self.trace {
            let payload = crate::readout::to_hex(&frame.payload);
            eprintln!("{direction} {:02x} {} {payload}", frame.kind, frame.seq);
        }
    }
}
