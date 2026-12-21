//! VGN V98Pro V4 wireless keyboard (VID 391D), "ByKeyboard" Sparklink family.
//!
//! Ported from krisgfx9 a89e079a (mux1qaq-hub, GPL-3.0-or-later). The 8K/1K wired boards (200B /
//! 200C) and their 2.4 GHz dongles (2A03 / 2A04) answer a read-only getBatteryStatus on the FF60:0061
//! collection: a 64-byte output report 9 carrying `87 00 00 01`, and a 64-byte input report 9 reply.
//! The level is payload byte 6 and the charging flags sit in the high nibble of payload byte 7; the
//! last byte is an additive checksum over the report id and the first 62 payload bytes.
//!
//!   request  09 87 00 00 01 00 00 00 ... <checksum>
//!   reply    09 87 00 00 01 00 02 LL FF ... <checksum>   LL = level %, FF high nibble = charging
//!
//! Only this read is sent. A real hardware capture (09 87 00 00 01 00 02 1E 00 ... 4E -> 30 %, not
//! charging) is reproduced in the tests. The rest of the Sparklink "bykeyboard" SDK family is not
//! mapped here - only these four confirmed V98Pro V4 ids. A silent board is not reported or claimed.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::drivers::sdi;
use crate::hid::{HidColl, HidDev, product_string};
use crate::util::fnv1a;

const VID: u16 = 0x391D;
/// (pid, receiver): the wired 8K/1K boards and their 2.4 GHz dongles.
const MODELS: [(u16, bool); 4] = [(0x200B, false), (0x200C, false), (0x2A03, true), (0x2A04, true)];
const REPORT: u8 = 0x09;
const CMD: u8 = 0x87;
const REPLY_MS: u64 = 1500;

/// The 64-byte getBatteryStatus output report (report id 9 + 63-byte packet, additive checksum).
fn request() -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = REPORT;
    r[1] = CMD;
    r[4] = 0x01; // total packets
    r[63] = checksum(&r);
    r
}

/// (255 - (report id + payload[0..62])) & 0xFF, the packet's trailing checksum byte.
fn checksum(r: &[u8; 64]) -> u8 {
    let sum: u32 = REPORT as u32 + r[1..63].iter().map(|&b| b as u32).sum::<u32>();
    ((255 - (sum & 0xFF)) & 0xFF) as u8
}

/// Decodes one input report (report id included): (level, charging). The header, payload length,
/// checksum and 0..100 range are all checked before a reading is accepted. Pure: unit-tested.
fn parse(r: &[u8]) -> Option<(i32, bool)> {
    if r.len() < 64 || r[0] != REPORT || r[1] != CMD || r[2] != 0x00 || r[4] != 0x01 || r[5] != 0x00 || r[6] < 2 {
        return None;
    }
    let mut buf = [0u8; 64];
    buf.copy_from_slice(&r[..64]);
    if r[63] != checksum(&buf) {
        return None;
    }
    let level = r[7];
    if level > 100 {
        return None;
    }
    Some((level as i32, (r[8] & 0xF0) != 0))
}

fn is_vendor_coll(c: &HidColl) -> bool {
    c.page() == 0xFF60 && c.usage() == 0x0061 && c.in_len() >= 64
}

pub fn poll(ctx: &mut PollContext) {
    for (pid, receiver) in MODELS {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        let Some(c) = ctx.find(VID, pid, is_vendor_coll).into_iter().next() else { continue };
        let Some(d) = HidDev::open(&c) else { continue };
        let Some((percent, charging)) = d.ask(&request(), REPLY_MS, parse) else { continue };
        let ck = fnv1a(&sdi::container_of_interface(&c.path).unwrap_or_else(|| c.path.clone()));
        let product = product_string(&c);
        ctx.add(
            DeviceStatus {
                key: format!("vgn:v98prov4:{pid:04x}:{ck:08x}"),
                name: if product.is_empty() { "VGN V98Pro V4".to_string() } else { product },
                kind: DeviceKind::Keyboard,
                via: if receiver { "2.4 GHz receiver" } else { "USB cable" }.into(),
                percent,
                charging,
                charge_reported: true,
                hw: Some((VID, pid)),
                grace_sec: 600,
                ..Default::default()
            },
            VID,
            pid,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real hardware capture: 09 87 00 00 01 00 02 1E 00 ... 4E -> 30 %, not charging.
    fn capture() -> [u8; 64] {
        let mut r = [0u8; 64];
        r[0] = 0x09;
        r[1] = 0x87;
        r[4] = 0x01;
        r[6] = 0x02;
        r[7] = 30;
        r[8] = 0x00;
        r[63] = 0x4E;
        r
    }

    #[test]
    fn request_matches_the_capture_checksum() {
        let r = request();
        assert_eq!(r[0], 0x09);
        assert_eq!(r[1], 0x87);
        assert_eq!(r[4], 0x01);
        assert_eq!(r[63], 0x6E);
    }

    #[test]
    fn decodes_the_hardware_capture() {
        assert_eq!(parse(&capture()), Some((30, false)));
        // Charging flag in the high nibble of payload byte 7 (reply[8]); checksum recomputed.
        let mut c = capture();
        c[8] = 0x10;
        c[63] = checksum(&c);
        assert_eq!(parse(&c), Some((30, true)));
    }

    #[test]
    fn rejects_bad_checksum_range_length_and_command() {
        let mut c = capture();
        c[63] ^= 0x01;
        assert_eq!(parse(&c), None);
        // Out-of-range level (re-checksummed so only the range rejects it).
        let mut hi = capture();
        hi[7] = 101;
        hi[63] = checksum(&hi);
        assert_eq!(parse(&hi), None);
        // Payload length < 2.
        let mut short = capture();
        short[6] = 1;
        short[63] = checksum(&short);
        assert_eq!(parse(&short), None);
        // Wrong command.
        let mut cmd = capture();
        cmd[1] = 0x84;
        cmd[63] = checksum(&cmd);
        assert_eq!(parse(&cmd), None);
        // Truncated frame.
        assert_eq!(parse(&capture()[..63]), None);
        assert_eq!(parse(&[]), None);
        // The boundaries are valid.
        for level in [0u8, 100] {
            let mut b = capture();
            b[7] = level;
            b[63] = checksum(&b);
            assert_eq!(parse(&b), Some((level as i32, false)));
        }
    }

    #[test]
    fn only_the_confirmed_collection_and_ids() {
        let c = HidColl { vid: VID, pid: 0x2A03, usage_page: 0xFF60, usage_id: 0x0061, input_len: 64, ..Default::default() };
        assert!(is_vendor_coll(&c));
        let mut kbd = c.clone();
        kbd.usage_page = 0x0001;
        kbd.usage_id = 0x0006;
        assert!(!is_vendor_coll(&kbd));
        // The four confirmed ids; other 391D ids (Rongyuan / Beiying) are not this driver's.
        assert!(MODELS.iter().any(|&(p, _)| p == 0x200B) && MODELS.iter().any(|&(p, _)| p == 0x2A04));
        assert!(!MODELS.iter().any(|&(p, _)| p == 0x2A05 || p == 0x2017));
    }
}
