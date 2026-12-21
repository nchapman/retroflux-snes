//! Checked 65C816 dispatch and fetch-window lengths. The length probe is
//! needed only near a mapping boundary; it must not fetch any operands.

use super::ops::*;
use super::ops_implied::*;
use super::{Cpu, System};
use retroflux_cpu::{assert_byte_map, decoder};

// Share rows between the two exhaustive decoders. Using the handler as the
// label keeps identify() tied to the function that actually runs.
macro_rules! opcode_rows {
    ($m:ident, $x:ident; $($byte:tt => $handler:ident($length:tt)),+ $(,)?) => {
        #[decoder(8, identify = identify)]
        #[inline(always)]
        pub(super) fn execute(cpu: &mut Cpu, sys: &mut System, opcode: u8) {
            match opcode {
                $($handler($byte) => $handler(cpu, sys),)+
            }
        }

        assert_byte_map!(identify);

        #[decoder(8)]
        pub(super) fn op_length(opcode: u8, cpu: &Cpu) -> u8 {
            let $m = 2 + u8::from(!cpu.e && !cpu.m());
            let $x = 2 + u8::from(!cpu.e && !cpu.ix());
            match opcode {
                $($handler($byte) => $length,)+
            }
        }
    };
}

// Total bytes in parentheses. m and x include the live immediate width.
opcode_rows! { m, x;
    0x00 => brk(2),      0x01 => ora_dix(2),  0x02 => cop(2),      0x03 => ora_s(2),
    0x04 => tsb_d(2),    0x05 => ora_d(2),    0x06 => asl_d(2),    0x07 => ora_dil(2),
    0x08 => php(1),      0x09 => ora_imm(m),  0x0a => asl_a(1),    0x0b => phd(1),
    0x0c => tsb_abs(3),  0x0d => ora_abs(3),  0x0e => asl_abs(3),  0x0f => ora_long(4),
    0x10 => bpl(2),      0x11 => ora_diy(2),  0x12 => ora_di(2),   0x13 => ora_dsy(2),
    0x14 => trb_d(2),    0x15 => ora_dx(2),   0x16 => asl_dx(2),   0x17 => ora_dily(2),
    0x18 => clc(1),      0x19 => ora_absy(3), 0x1a => inc_a(1),    0x1b => tcs(1),
    0x1c => trb_abs(3),  0x1d => ora_absx(3), 0x1e => asl_absx(3), 0x1f => ora_longx(4),

    0x20 => jsr(3),      0x21 => and_dix(2),  0x22 => jsl(4),      0x23 => and_s(2),
    0x24 => bit_d(2),    0x25 => and_d(2),    0x26 => rol_d(2),    0x27 => and_dil(2),
    0x28 => plp(1),      0x29 => and_imm(m),  0x2a => rol_a(1),    0x2b => pld(1),
    0x2c => bit_abs(3),  0x2d => and_abs(3),  0x2e => rol_abs(3),  0x2f => and_long(4),
    0x30 => bmi(2),      0x31 => and_diy(2),  0x32 => and_di(2),   0x33 => and_dsy(2),
    0x34 => bit_dx(2),   0x35 => and_dx(2),   0x36 => rol_dx(2),   0x37 => and_dily(2),
    0x38 => sec(1),      0x39 => and_absy(3), 0x3a => dec_a(1),    0x3b => tsc(1),
    0x3c => bit_absx(3), 0x3d => and_absx(3), 0x3e => rol_absx(3), 0x3f => and_longx(4),

    0x40 => rti(1),      0x41 => eor_dix(2),  0x42 => wdm(2),      0x43 => eor_s(2),
    0x44 => mvp(3),      0x45 => eor_d(2),    0x46 => lsr_d(2),    0x47 => eor_dil(2),
    0x48 => pha(1),      0x49 => eor_imm(m),  0x4a => lsr_a(1),    0x4b => phk(1),
    0x4c => jmp_abs(3),  0x4d => eor_abs(3),  0x4e => lsr_abs(3),  0x4f => eor_long(4),
    0x50 => bvc(2),      0x51 => eor_diy(2),  0x52 => eor_di(2),   0x53 => eor_dsy(2),
    0x54 => mvn(3),      0x55 => eor_dx(2),   0x56 => lsr_dx(2),   0x57 => eor_dily(2),
    0x58 => cli(1),      0x59 => eor_absy(3), 0x5a => phy(1),      0x5b => tcd(1),
    0x5c => jml_long(4), 0x5d => eor_absx(3), 0x5e => lsr_absx(3), 0x5f => eor_longx(4),

    0x60 => rts(1),      0x61 => adc_dix(2),  0x62 => per(3),      0x63 => adc_s(2),
    0x64 => stz_d(2),    0x65 => adc_d(2),    0x66 => ror_d(2),    0x67 => adc_dil(2),
    0x68 => pla(1),      0x69 => adc_imm(m),  0x6a => ror_a(1),    0x6b => rtl(1),
    0x6c => jmp_ind(3),  0x6d => adc_abs(3),  0x6e => ror_abs(3),  0x6f => adc_long(4),
    0x70 => bvs(2),      0x71 => adc_diy(2),  0x72 => adc_di(2),   0x73 => adc_dsy(2),
    0x74 => stz_dx(2),   0x75 => adc_dx(2),   0x76 => ror_dx(2),   0x77 => adc_dily(2),
    0x78 => sei(1),      0x79 => adc_absy(3), 0x7a => ply(1),      0x7b => tdc(1),
    0x7c => jmp_indx(3), 0x7d => adc_absx(3), 0x7e => ror_absx(3), 0x7f => adc_longx(4),

    0x80 => bra(2),      0x81 => sta_dix(2),  0x82 => brl(3),      0x83 => sta_s(2),
    0x84 => sty_d(2),    0x85 => sta_d(2),    0x86 => stx_d(2),    0x87 => sta_dil(2),
    0x88 => dey(1),      0x89 => bit_imm(m),  0x8a => txa(1),      0x8b => phb(1),
    0x8c => sty_abs(3),  0x8d => sta_abs(3),  0x8e => stx_abs(3),  0x8f => sta_long(4),
    0x90 => bcc(2),      0x91 => sta_diy(2),  0x92 => sta_di(2),   0x93 => sta_dsy(2),
    0x94 => sty_dx(2),   0x95 => sta_dx(2),   0x96 => stx_dy(2),   0x97 => sta_dily(2),
    0x98 => tya(1),      0x99 => sta_absy(3), 0x9a => txs(1),      0x9b => txy(1),
    0x9c => stz_abs(3),  0x9d => sta_absx(3), 0x9e => stz_absx(3), 0x9f => sta_longx(4),

    0xa0 => ldy_imm(x),  0xa1 => lda_dix(2),  0xa2 => ldx_imm(x),  0xa3 => lda_s(2),
    0xa4 => ldy_d(2),    0xa5 => lda_d(2),    0xa6 => ldx_d(2),    0xa7 => lda_dil(2),
    0xa8 => tay(1),      0xa9 => lda_imm(m),  0xaa => tax(1),      0xab => plb(1),
    0xac => ldy_abs(3),  0xad => lda_abs(3),  0xae => ldx_abs(3),  0xaf => lda_long(4),
    0xb0 => bcs(2),      0xb1 => lda_diy(2),  0xb2 => lda_di(2),   0xb3 => lda_dsy(2),
    0xb4 => ldy_dx(2),   0xb5 => lda_dx(2),   0xb6 => ldx_dy(2),   0xb7 => lda_dily(2),
    0xb8 => clv(1),      0xb9 => lda_absy(3), 0xba => tsx(1),      0xbb => tyx(1),
    0xbc => ldy_absx(3), 0xbd => lda_absx(3), 0xbe => ldx_absy(3), 0xbf => lda_longx(4),

    0xc0 => cpy_imm(x),  0xc1 => cmp_dix(2),  0xc2 => rep(2),      0xc3 => cmp_s(2),
    0xc4 => cpy_d(2),    0xc5 => cmp_d(2),    0xc6 => dec_d(2),    0xc7 => cmp_dil(2),
    0xc8 => iny(1),      0xc9 => cmp_imm(m),  0xca => dex(1),      0xcb => wai(1),
    0xcc => cpy_abs(3),  0xcd => cmp_abs(3),  0xce => dec_abs(3),  0xcf => cmp_long(4),
    0xd0 => bne(2),      0xd1 => cmp_diy(2),  0xd2 => cmp_di(2),   0xd3 => cmp_dsy(2),
    0xd4 => pei(2),      0xd5 => cmp_dx(2),   0xd6 => dec_dx(2),   0xd7 => cmp_dily(2),
    0xd8 => cld(1),      0xd9 => cmp_absy(3), 0xda => phx(1),      0xdb => stp(1),
    0xdc => jml_ind(3),  0xdd => cmp_absx(3), 0xde => dec_absx(3), 0xdf => cmp_longx(4),

    0xe0 => cpx_imm(x),  0xe1 => sbc_dix(2),  0xe2 => sep(2),      0xe3 => sbc_s(2),
    0xe4 => cpx_d(2),    0xe5 => sbc_d(2),    0xe6 => inc_d(2),    0xe7 => sbc_dil(2),
    0xe8 => inx(1),      0xe9 => sbc_imm(m),  0xea => nop(1),      0xeb => xba(1),
    0xec => cpx_abs(3),  0xed => sbc_abs(3),  0xee => inc_abs(3),  0xef => sbc_long(4),
    0xf0 => beq(2),      0xf1 => sbc_diy(2),  0xf2 => sbc_di(2),   0xf3 => sbc_dsy(2),
    0xf4 => pea(3),      0xf5 => sbc_dx(2),   0xf6 => inc_dx(2),   0xf7 => sbc_dily(2),
    0xf8 => sed(1),      0xf9 => sbc_absy(3), 0xfa => plx(1),      0xfb => xce(1),
    0xfc => jsr_ind(3),  0xfd => sbc_absx(3), 0xfe => inc_absx(3), 0xff => sbc_longx(4),
}
