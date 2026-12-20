//! Profile physical bitplane-row requests before flips, palettes or mixing.
//! Track the gap in requests, not distinct keys or hypothetical cache hits.

use super::*;
use std::cell::RefCell;

const BYTES: usize = 65536;

struct History {
    // One last request per (depth, first byte). Zero means never observed.
    requests: Vec<u64>,
    writes: Vec<u64>,
    sequence: u64,
    boundary: u64,
}

thread_local! {
    static HISTORY: RefCell<History> = RefCell::new(History {
        requests: vec![0; 3 * BYTES],
        writes: vec![0; BYTES],
        sequence: 0,
        boundary: 0,
    });
}

pub(super) fn clear() {
    HISTORY.with_borrow_mut(|h| h.boundary = h.sequence);
}

pub(crate) fn vram_write(address: usize, changed: bool) {
    add(if changed { VramChanged } else { VramSame }, 1);
    if changed {
        // A write after request N invalidates any dependent row last used
        // at or before N. Even changing back before the next use counts.
        HISTORY.with_borrow_mut(|h| h.writes[address] = h.sequence);
    }
}

pub(crate) fn decode(first: usize, tile_shift: u32) {
    let bucket = HISTORY.with_borrow_mut(|h| {
        let depth = (tile_shift - 4) as usize;
        let key = depth * BYTES + (first & 0xffff);
        h.sequence += 1;
        let last = std::mem::replace(&mut h.requests[key], h.sequence);
        if last <= h.boundary {
            return ReuseCold;
        }
        for plane in 0..1 << depth {
            let lo = first + 16 * plane;
            if h.writes[lo & 0xffff] >= last || h.writes[(lo + 1) & 0xffff] >= last {
                return ReuseInvalid;
            }
        }
        match h.sequence - last {
            1..=8 => ReuseNear,
            9..=64 => ReuseMid,
            65..=512 => ReuseFar,
            _ => ReuseDistant,
        }
    });
    add(bucket, 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_count_requests_and_stop_at_the_capture_boundary() {
        for (gap, bucket) in [
            (1, "1-8"),
            (8, "1-8"),
            (9, "9-64"),
            (64, "9-64"),
            (65, "65-512"),
            (512, "65-512"),
            (513, "513plus"),
        ] {
            reset();
            decode(2, 4);
            for i in 1..gap {
                decode(2 + i * 2, 4);
            }
            decode(2, 4);
            let counts = take_summary();
            assert_eq!(counts["dist.ppu.row_reuse.cold"], gap as u64);
            assert_eq!(counts[format!("dist.ppu.row_reuse.{bucket}").as_str()], 1);
            decode(2, 4);
            assert_eq!(take()["dist.ppu.row_reuse.cold"], 1);
        }
    }

    #[test]
    fn invalidation_follows_each_wrapping_plane_pair_at_the_requested_depth() {
        reset();
        for shift in 4..=6 {
            decode(0xfff0, shift);
        }
        vram_write(1, true);
        vram_write(0xfff0, false);
        for shift in 4..=6 {
            decode(0xfff0, shift);
        }
        vram_write(32, true);
        decode(0xfff0, 6);
        decode(0xfff0, 6);
        let counts = take_summary();
        assert_eq!(counts["dist.ppu.row_reuse.cold"], 3);
        assert_eq!(counts["dist.ppu.row_reuse.invalidated"], 3);
        assert_eq!(counts["dist.ppu.row_reuse.1-8"], 2);
    }
}
