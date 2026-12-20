//! Wire format: one tag byte plus two 4-byte values. Codes are Linux evdev codes.
//! The protocol version lives in the TLS ALPN name (see `tls.rs`).

pub const LEN: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    // f32, not integers: slow motion arrives as fractions of a pixel.
    Motion(f32, f32),
    Button(u32, bool),
    Key(u32, bool),
    Scroll(f32, f32),
    Wheel(i32, i32),
    /// Server left the client: release everything that is held.
    Leave,
    /// Server -> client: the pointer enters at this height (0 = top, 1 = bottom).
    Enter(f32),
    /// Client -> server: the pointer left through the left edge at this height.
    Return(f32),
    /// Sent every second in both directions, silence means the peer is gone.
    Ping,
}

impl Event {
    pub fn encode(self) -> [u8; LEN] {
        let (tag, a, b) = match self {
            Event::Motion(x, y) => (1, x.to_bits(), y.to_bits()),
            Event::Button(c, p) => (2, c, p.into()),
            Event::Key(c, p) => (3, c, p.into()),
            Event::Scroll(x, y) => (4, x.to_bits(), y.to_bits()),
            Event::Wheel(x, y) => (5, x as u32, y as u32),
            Event::Leave => (6, 0, 0),
            Event::Ping => (7, 0, 0),
            Event::Enter(r) => (8, r.to_bits(), 0),
            Event::Return(r) => (9, r.to_bits(), 0),
        };
        let mut out = [tag; LEN];
        out[1..5].copy_from_slice(&a.to_be_bytes());
        out[5..].copy_from_slice(&b.to_be_bytes());
        out
    }

    /// `None` for an unknown tag: the peer is broken, drop the connection.
    pub fn decode(m: [u8; LEN]) -> Option<Event> {
        let a = u32::from_be_bytes([m[1], m[2], m[3], m[4]]);
        let b = u32::from_be_bytes([m[5], m[6], m[7], m[8]]);
        Some(match m[0] {
            1 => Event::Motion(f32::from_bits(a), f32::from_bits(b)),
            2 => Event::Button(a, b != 0),
            3 => Event::Key(a, b != 0),
            4 => Event::Scroll(f32::from_bits(a), f32::from_bits(b)),
            5 => Event::Wheel(a as i32, b as i32),
            6 => Event::Leave,
            7 => Event::Ping,
            8 => Event::Enter(f32::from_bits(a)),
            9 => Event::Return(f32::from_bits(a)),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for e in [
            Event::Motion(0.41666666, -5.0),
            Event::Button(272, true),
            Event::Key(30, false),
            Event::Scroll(-1.5, 0.0),
            Event::Wheel(-120, 120),
            Event::Leave,
            Event::Ping,
            Event::Enter(0.25),
            Event::Return(1.0),
        ] {
            assert_eq!(Event::decode(e.encode()), Some(e));
        }
        assert_eq!(Event::decode([0; LEN]), None);
    }
}
