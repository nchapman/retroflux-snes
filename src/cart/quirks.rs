//! Per-title settings the pinned reference applies at load. This is the
//! only place a cartridge title may change behavior. List only overrides
//! that exist in the pin, and describe a board by its header when possible.

use crate::clock::RENDER_START;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    /// H-count at which a whole line samples its registers. Titles that
    /// change them mid-line need another compromise than the default.
    pub render_start: i32,
    /// Initial RAM byte, where the board's own default does not suit.
    pub sram_fill: Option<u8>,
}

impl Default for Quirks {
    fn default() -> Self {
        Self {
            render_start: RENDER_START,
            sram_fill: None,
        }
    }
}

impl Quirks {
    /// Look up the title field with the map-mode byte that follows it, and
    /// the four-byte game code.
    pub(super) fn find(field: &[u8; 22], code: &[u8]) -> Self {
        let render = |render_start| Self {
            render_start,
            ..Self::default()
        };
        let fill = |byte| Self {
            sram_fill: Some(byte),
            ..Self::default()
        };
        match title(field) {
            b"NHL '94" | b"NHL PROHOCKEY'94" | b"FIREPOWER 2000" | b"SUPER SWIV" => render(32),
            b"AIR STRIKE PATROL"
            | b"DESERT FIGHTER"
            | b"FULL THROTTLE RACING"
            | b"Sugoro Quest++"
            | b"DERBY STALLION 98" => render(128),
            b"SUPER DRIFT OUT"
            | b"SATAN IS OUR FATHER!"
            | b"S.F.S.95 della SerieA"
            | b"goemon 4" => fill(0),
            // SD Gundam Gaiden: Knight Gundam Monogatari, in JIS X 0201.
            b"SFX \xc5\xb2\xc4\xb6\xde\xdd\xc0\xde\xd1\xd3\xc9\xb6\xde\xc0\xd8 1" => fill(0x6b),
            _ if code == b"AACJ" => fill(0), // Nichibutsu Arcade Classics
            _ => Self::default(),
        }
    }
}

/// Trim like the pin: a title ends at a NUL, then loses trailing spaces.
/// One that fills all 21 bytes runs into the map mode, so it only matches
/// when that byte is itself a space (slow LoROM).
fn title(field: &[u8; 22]) -> &[u8] {
    let end = field.iter().position(|&b| b == 0).unwrap_or(22);
    let end = if end == 22 && field[20] == b' ' {
        21
    } else {
        end
    };
    field[..end].trim_ascii_end()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(name: &[u8], map_mode: u8) -> Quirks {
        let mut field = [b' '; 22];
        field[..name.len()].copy_from_slice(name);
        field[21] = map_mode;
        Quirks::find(&field, b"    ")
    }

    #[test]
    fn titles_match_whole_and_case_sensitively() {
        assert_eq!(find(b"NHL '94", 0x20).render_start, 32);
        assert_eq!(find(b"NHL '94\0", 0x31).render_start, 32);
        assert_eq!(find(b"DESERT FIGHTER", 0x30).render_start, 128);
        for other in [&b"NHL '94 X"[..], b"NHL '9", b" NHL '94", b"nhl '94", b""] {
            assert_eq!(find(other, 0x20), Quirks::default());
        }
    }

    #[test]
    fn a_title_filling_its_field_needs_a_blank_map_mode() {
        for (name, fill) in [
            (&b"S.F.S.95 della SerieA"[..], 0),
            (
                b"SFX \xc5\xb2\xc4\xb6\xde\xdd\xc0\xde\xd1\xd3\xc9\xb6\xde\xc0\xd8 1",
                0x6b,
            ),
        ] {
            assert_eq!(find(name, 0x20).sram_fill, Some(fill));
            assert_eq!(find(name, 0x30).sram_fill, None);
        }
        assert_eq!(find(b"SATAN IS OUR FATHER!", 0x30).sram_fill, Some(0));
    }

    #[test]
    fn a_game_code_identifies_one_cartridge_without_its_title() {
        let field = [b'?'; 22];
        assert_eq!(Quirks::find(&field, b"AACJ").sram_fill, Some(0));
        assert_eq!(Quirks::find(&field, b"AACE"), Quirks::default());
    }
}
