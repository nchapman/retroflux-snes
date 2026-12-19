//! Opcode dispatch table, indexed by opcode byte.
//!
//! Instructions that change the M or X flags take effect for the following
//! opcode because every handler reads the flags when it executes.

use super::ops::*;
use super::ops_implied::*;
use super::{Cpu, System};

// Keep the test table and the inlinable opcode dispatch in sync.
macro_rules! instructions {
    ($($opcode:literal => $op:ident),+ $(,)?) => {
        #[cfg(test)]
        type Inst = fn(&mut Cpu, &mut System);

        #[cfg(test)]
        pub(super) static TABLE: [Inst; 256] = [$($op),+];

        #[inline(always)]
        pub(super) fn execute(cpu: &mut Cpu, sys: &mut System, opcode: u8) {
            match opcode {
                $($opcode => $op(cpu, sys),)+
            }
        }
    }
}

instructions! {
    0x00 => brk, 0x01 => ora_dix, 0x02 => cop, 0x03 => ora_s,
    0x04 => tsb_d, 0x05 => ora_d, 0x06 => asl_d, 0x07 => ora_dil,
    0x08 => php, 0x09 => ora_imm, 0x0a => asl_a, 0x0b => phd,
    0x0c => tsb_abs, 0x0d => ora_abs, 0x0e => asl_abs, 0x0f => ora_long,
    0x10 => bpl, 0x11 => ora_diy, 0x12 => ora_di, 0x13 => ora_dsy,
    0x14 => trb_d, 0x15 => ora_dx, 0x16 => asl_dx, 0x17 => ora_dily,
    0x18 => clc, 0x19 => ora_absy, 0x1a => inc_a, 0x1b => tcs,
    0x1c => trb_abs, 0x1d => ora_absx, 0x1e => asl_absx, 0x1f => ora_longx,
    0x20 => jsr, 0x21 => and_dix, 0x22 => jsl, 0x23 => and_s,
    0x24 => bit_d, 0x25 => and_d, 0x26 => rol_d, 0x27 => and_dil,
    0x28 => plp, 0x29 => and_imm, 0x2a => rol_a, 0x2b => pld,
    0x2c => bit_abs, 0x2d => and_abs, 0x2e => rol_abs, 0x2f => and_long,
    0x30 => bmi, 0x31 => and_diy, 0x32 => and_di, 0x33 => and_dsy,
    0x34 => bit_dx, 0x35 => and_dx, 0x36 => rol_dx, 0x37 => and_dily,
    0x38 => sec, 0x39 => and_absy, 0x3a => dec_a, 0x3b => tsc,
    0x3c => bit_absx, 0x3d => and_absx, 0x3e => rol_absx, 0x3f => and_longx,
    0x40 => rti, 0x41 => eor_dix, 0x42 => wdm, 0x43 => eor_s,
    0x44 => mvp, 0x45 => eor_d, 0x46 => lsr_d, 0x47 => eor_dil,
    0x48 => pha, 0x49 => eor_imm, 0x4a => lsr_a, 0x4b => phk,
    0x4c => jmp_abs, 0x4d => eor_abs, 0x4e => lsr_abs, 0x4f => eor_long,
    0x50 => bvc, 0x51 => eor_diy, 0x52 => eor_di, 0x53 => eor_dsy,
    0x54 => mvn, 0x55 => eor_dx, 0x56 => lsr_dx, 0x57 => eor_dily,
    0x58 => cli, 0x59 => eor_absy, 0x5a => phy, 0x5b => tcd,
    0x5c => jml_long, 0x5d => eor_absx, 0x5e => lsr_absx, 0x5f => eor_longx,
    0x60 => rts, 0x61 => adc_dix, 0x62 => per, 0x63 => adc_s,
    0x64 => stz_d, 0x65 => adc_d, 0x66 => ror_d, 0x67 => adc_dil,
    0x68 => pla, 0x69 => adc_imm, 0x6a => ror_a, 0x6b => rtl,
    0x6c => jmp_ind, 0x6d => adc_abs, 0x6e => ror_abs, 0x6f => adc_long,
    0x70 => bvs, 0x71 => adc_diy, 0x72 => adc_di, 0x73 => adc_dsy,
    0x74 => stz_dx, 0x75 => adc_dx, 0x76 => ror_dx, 0x77 => adc_dily,
    0x78 => sei, 0x79 => adc_absy, 0x7a => ply, 0x7b => tdc,
    0x7c => jmp_indx, 0x7d => adc_absx, 0x7e => ror_absx, 0x7f => adc_longx,
    0x80 => bra, 0x81 => sta_dix, 0x82 => brl, 0x83 => sta_s,
    0x84 => sty_d, 0x85 => sta_d, 0x86 => stx_d, 0x87 => sta_dil,
    0x88 => dey, 0x89 => bit_imm, 0x8a => txa, 0x8b => phb,
    0x8c => sty_abs, 0x8d => sta_abs, 0x8e => stx_abs, 0x8f => sta_long,
    0x90 => bcc, 0x91 => sta_diy, 0x92 => sta_di, 0x93 => sta_dsy,
    0x94 => sty_dx, 0x95 => sta_dx, 0x96 => stx_dy, 0x97 => sta_dily,
    0x98 => tya, 0x99 => sta_absy, 0x9a => txs, 0x9b => txy,
    0x9c => stz_abs, 0x9d => sta_absx, 0x9e => stz_absx, 0x9f => sta_longx,
    0xa0 => ldy_imm, 0xa1 => lda_dix, 0xa2 => ldx_imm, 0xa3 => lda_s,
    0xa4 => ldy_d, 0xa5 => lda_d, 0xa6 => ldx_d, 0xa7 => lda_dil,
    0xa8 => tay, 0xa9 => lda_imm, 0xaa => tax, 0xab => plb,
    0xac => ldy_abs, 0xad => lda_abs, 0xae => ldx_abs, 0xaf => lda_long,
    0xb0 => bcs, 0xb1 => lda_diy, 0xb2 => lda_di, 0xb3 => lda_dsy,
    0xb4 => ldy_dx, 0xb5 => lda_dx, 0xb6 => ldx_dy, 0xb7 => lda_dily,
    0xb8 => clv, 0xb9 => lda_absy, 0xba => tsx, 0xbb => tyx,
    0xbc => ldy_absx, 0xbd => lda_absx, 0xbe => ldx_absy, 0xbf => lda_longx,
    0xc0 => cpy_imm, 0xc1 => cmp_dix, 0xc2 => rep, 0xc3 => cmp_s,
    0xc4 => cpy_d, 0xc5 => cmp_d, 0xc6 => dec_d, 0xc7 => cmp_dil,
    0xc8 => iny, 0xc9 => cmp_imm, 0xca => dex, 0xcb => wai,
    0xcc => cpy_abs, 0xcd => cmp_abs, 0xce => dec_abs, 0xcf => cmp_long,
    0xd0 => bne, 0xd1 => cmp_diy, 0xd2 => cmp_di, 0xd3 => cmp_dsy,
    0xd4 => pei, 0xd5 => cmp_dx, 0xd6 => dec_dx, 0xd7 => cmp_dily,
    0xd8 => cld, 0xd9 => cmp_absy, 0xda => phx, 0xdb => stp,
    0xdc => jml_ind, 0xdd => cmp_absx, 0xde => dec_absx, 0xdf => cmp_longx,
    0xe0 => cpx_imm, 0xe1 => sbc_dix, 0xe2 => sep, 0xe3 => sbc_s,
    0xe4 => cpx_d, 0xe5 => sbc_d, 0xe6 => inc_d, 0xe7 => sbc_dil,
    0xe8 => inx, 0xe9 => sbc_imm, 0xea => nop, 0xeb => xba,
    0xec => cpx_abs, 0xed => sbc_abs, 0xee => inc_abs, 0xef => sbc_long,
    0xf0 => beq, 0xf1 => sbc_diy, 0xf2 => sbc_di, 0xf3 => sbc_dsy,
    0xf4 => pea, 0xf5 => sbc_dx, 0xf6 => inc_dx, 0xf7 => sbc_dily,
    0xf8 => sed, 0xf9 => sbc_absy, 0xfa => plx, 0xfb => xce,
    0xfc => jsr_ind, 0xfd => sbc_absx, 0xfe => inc_absx, 0xff => sbc_longx,
}

/// Bytes occupied by each opcode with 8-bit memory and index registers
/// (the immediate forms grow with the register widths; see
/// [`op_length`]).
static LENGTHS_8_BIT: [u8; 256] = [
    2, 2, 2, 2, 2, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // 0
    2, 2, 2, 2, 2, 2, 2, 2, 1, 3, 1, 1, 3, 3, 3, 4, // 1
    3, 2, 4, 2, 2, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // 2
    2, 2, 2, 2, 2, 2, 2, 2, 1, 3, 1, 1, 3, 3, 3, 4, // 3
    1, 2, 2, 2, 3, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // 4
    2, 2, 2, 2, 3, 2, 2, 2, 1, 3, 1, 1, 4, 3, 3, 4, // 5
    1, 2, 3, 2, 2, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // 6
    2, 2, 2, 2, 2, 2, 2, 2, 1, 3, 1, 1, 3, 3, 3, 4, // 7
    2, 2, 3, 2, 2, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // 8
    2, 2, 2, 2, 2, 2, 2, 2, 1, 3, 1, 1, 3, 3, 3, 4, // 9
    2, 2, 2, 2, 2, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // A
    2, 2, 2, 2, 2, 2, 2, 2, 1, 3, 1, 1, 3, 3, 3, 4, // B
    2, 2, 2, 2, 2, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // C
    2, 2, 2, 2, 2, 2, 2, 2, 1, 3, 1, 1, 3, 3, 3, 4, // D
    2, 2, 2, 2, 2, 2, 2, 2, 1, 2, 1, 1, 3, 3, 3, 4, // E
    2, 2, 2, 2, 3, 2, 2, 2, 1, 3, 1, 1, 3, 3, 3, 4, // F
];

/// Immediate-operand opcodes that grow to three bytes with a 16-bit
/// accumulator (`M = 0`).
const LONG_WHEN_M16: [u8; 8] = [0x09, 0x29, 0x49, 0x69, 0x89, 0xa9, 0xc9, 0xe9];
/// Immediate-operand opcodes that grow to three bytes with 16-bit index
/// registers (`X = 0`).
const LONG_WHEN_X16: [u8; 4] = [0xa0, 0xa2, 0xc0, 0xe0];

/// Byte length used by the fetch boundary check for `opcode` under the
/// current register widths.
pub(super) fn op_length(opcode: u8, memory16: bool, index16: bool) -> u8 {
    if memory16 && LONG_WHEN_M16.contains(&opcode) || index16 && LONG_WHEN_X16.contains(&opcode) {
        return 3;
    }
    LENGTHS_8_BIT[usize::from(opcode)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_one_entry_per_opcode() {
        assert_eq!(TABLE.len(), 256);
        assert_eq!(LENGTHS_8_BIT.len(), 256);
    }

    #[test]
    fn lengths_follow_register_widths() {
        assert_eq!(op_length(0x5c, false, false), 4);
        assert_eq!(op_length(0x13, false, false), 2);
        // Immediate operands grow with the register width they load.
        assert_eq!(op_length(0xa9, true, false), 3);
        assert_eq!(op_length(0xa9, false, false), 2);
        assert_eq!(op_length(0xa2, false, true), 3);
        assert_eq!(op_length(0xa2, false, false), 2);
        // The index width never affects accumulator immediates.
        assert_eq!(op_length(0xa9, false, true), 2);
    }
}
