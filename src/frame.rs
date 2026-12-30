//! The framing around every message: `3e`, then the escaped type, sequence number, length
//! (u32, big endian), payload and checksum, then `3c`.

const START: u8 = 0x3e;
const END: u8 = 0x3c;
const ESCAPE: u8 = 0x3d;
/// Escaping clears this bit of the byte that follows `ESCAPE`.
const ESCAPE_BIT: u8 = 0x10;
/// Far more than any reply (the longest seen is under 200 bytes).
const MAX_FRAME: usize = 16 * 1024;

pub const ACK: u8 = 0x01;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub seq: u8,
    pub payload: Vec<u8>,
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, b| sum.wrapping_add(*b))
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![self.kind, self.seq];
        let len = u32::try_from(self.payload.len()).expect("payloads are a few bytes");
        body.extend(len.to_be_bytes());
        body.extend(&self.payload);
        body.push(checksum(&body));

        let mut out = vec![START];
        for b in body {
            if matches!(b, START | END | ESCAPE) {
                out.extend([ESCAPE, b & !ESCAPE_BIT]);
            } else {
                out.push(b);
            }
        }
        out.push(END);
        out
    }

    /// Decodes what is between the start and end markers.
    fn decode(escaped: &[u8]) -> Option<Self> {
        let mut body = Vec::with_capacity(escaped.len());
        let mut bytes = escaped.iter();
        while let Some(&b) = bytes.next() {
            if b == ESCAPE {
                let raw = bytes.next()? | ESCAPE_BIT;
                if !matches!(raw, START | END | ESCAPE) {
                    return None;
                }
                body.push(raw);
            } else {
                body.push(b);
            }
        }
        let (&sum, body) = body.split_last()?;
        let (header, payload) = body.split_at_checked(6)?;
        let len = u32::from_be_bytes(header[2..6].try_into().ok()?);
        if checksum(body) != sum || usize::try_from(len) != Ok(payload.len()) {
            return None;
        }
        Some(Self {
            kind: header[0],
            seq: header[1],
            payload: payload.to_vec(),
        })
    }
}

/// Finds frames in a byte stream. Damaged ones are dropped: they get no ACK, so the headset
/// sends them again.
#[derive(Default)]
pub struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend(bytes);
        if self.buffer.len() > MAX_FRAME {
            self.buffer.clear();
        }
    }

    pub fn next_frame(&mut self) -> Option<Frame> {
        while let Some(end) = self.buffer.iter().position(|b| *b == END) {
            let chunk: Vec<u8> = self.buffer.drain(..=end).collect();
            let start = chunk.iter().rposition(|b| *b == START);
            if let Some(frame) = start.and_then(|s| Frame::decode(&chunk[s + 1..end])) {
                return Some(frame);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(payload: &[u8]) -> Frame {
        Frame {
            kind: 0x0c,
            seq: 1,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn encodes_the_first_request() {
        let first = Frame {
            kind: 0x0c,
            seq: 0,
            payload: vec![0, 0],
        };
        assert_eq!(
            first.encode(),
            [0x3e, 0x0c, 0, 0, 0, 0, 2, 0, 0, 0x0e, 0x3c]
        );
    }

    #[test]
    fn markers_in_the_payload_survive() {
        let original = frame(&[0x3c, 0x3d, 0x3e, 0x2c]);
        let bytes = original.encode();
        assert_eq!(bytes.iter().filter(|b| **b == START).count(), 1);
        assert_eq!(bytes.iter().filter(|b| **b == END).count(), 1);
        let mut decoder = Decoder::default();
        decoder.push(&bytes);
        assert_eq!(decoder.next_frame(), Some(original));
        assert_eq!(decoder.next_frame(), None);
    }

    #[test]
    fn frames_split_over_reads_and_joined_in_one() {
        let (a, b) = (frame(&[1, 2]), frame(&[3]));
        let bytes = [a.encode(), b.encode()].concat();
        let mut decoder = Decoder::default();
        decoder.push(&bytes[..5]);
        assert_eq!(decoder.next_frame(), None);
        decoder.push(&bytes[5..]);
        assert_eq!(decoder.next_frame(), Some(a));
        assert_eq!(decoder.next_frame(), Some(b));
    }

    #[test]
    fn damaged_frames_are_dropped_and_the_next_one_is_read() {
        let mut damaged = frame(&[1, 2]).encode();
        damaged[7] ^= 1;
        let mut decoder = Decoder::default();
        decoder.push(&[0xff, 0x00]);
        decoder.push(&damaged);
        decoder.push(&frame(&[9]).encode());
        assert_eq!(decoder.next_frame(), Some(frame(&[9])));
    }
}
