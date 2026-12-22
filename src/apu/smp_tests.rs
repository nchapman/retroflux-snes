use super::{B, C, H, I, N, P, Spc700, SpcBus, Timer, V, Z, opcode_steps};
use crate::apu::bus::PortTrace;

#[test]
fn batched_timer_matches_single_cycles_across_target_and_enable_changes() {
    for frequency in [16, 128] {
        let mut batch = Timer::new();
        let mut single = batch;
        let mut seed = 717_u32;
        for target in [0, 1, 255, 17, 2, 128, 0, 3] {
            for i in 0..64 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let cycles = seed >> 18;
                for timer in [&mut batch, &mut single] {
                    timer.target = target;
                    timer.set_enable(i % 19 != 5);
                }
                batch.advance(cycles, frequency);
                for _ in 0..cycles {
                    single.stage1 += 1;
                    if single.stage1 == frequency {
                        single.stage1 = 0;
                        if single.enable {
                            single.stage2 = single.stage2.wrapping_add(1);
                            if single.stage2 == single.target {
                                single.stage2 = 0;
                                single.stage3 = (single.stage3 + 1) & 15;
                            }
                        }
                    }
                }
                assert_eq!(batch, single);
            }
        }
    }
}

// A one-cycle budget forces suspension at every step boundary and excludes
// polling-loop folding. Both schedules use the same instruction handlers.
fn run_single_cycles(cpu: &mut Spc700, bus: &mut SpcBus, cycles: i64) {
    for _ in 0..cycles {
        cpu.run(1, bus);
    }
}

fn instruction_signature(row: u8) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |byte: u8| hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    for low in 0..16 {
        let opcode = row << 4 | low;
        let steps = opcode_steps(opcode);
        for &cycles in &steps {
            mix(cycles as u8);
        }
        for operand in [0x24, 0xf4] {
            let (mut cpu, mut bus) = fixture(opcode, operand);
            for (i, x) in bus.ram[..0xf0].iter_mut().enumerate() {
                *x = (i as u8).wrapping_mul(37);
            }
            cpu.run(steps.iter().sum::<usize>() as i64, &mut bus);
            for byte in [cpu.a, cpu.x, cpu.y, cpu.sp, cpu.psw, cpu.step] {
                mix(byte);
            }
            for byte in cpu
                .pc
                .to_le_bytes()
                .into_iter()
                .chain(bus.ram.iter().copied())
            {
                mix(byte);
            }
        }
    }
    hash
}

// Captured from the positional table at 0bbe1f6. Each row covers sixteen
// instructions, including step timing, registers and RAM after execution.
#[test]
fn instruction_rows_match_frozen_effects() {
    let expected = [
        0x6752_e20a_8790_b494,
        0xfd25_4e74_4d18_c875,
        0xbd1e_d452_e7c0_3ffa,
        0x4df9_4702_30a5_9204,
        0x18cf_78ba_7871_a59d,
        0xe497_b357_6b52_1a96,
        0x8a0c_6c6e_3ab9_5b0c,
        0x70f0_5106_849b_b040,
        0x5064_bf02_70dc_dfad,
        0x102c_21ae_f887_b164,
        0x20b4_1e30_b77c_bb66,
        0x4379_b014_53a6_6a9c,
        0x036f_fafd_b2c8_841f,
        0x9dc3_98ce_f7fa_d3ce,
        0x24a6_a9de_1f2f_2483,
        0x2083_d27d_3238_a036,
    ];
    for (row, signature) in expected.into_iter().enumerate() {
        assert_eq!(instruction_signature(row as u8), signature, "row {row:x}");
    }
}

fn fixture(opcode: u8, operand: u8) -> (Spc700, SpcBus) {
    let mut cpu = Spc700::new();
    cpu.pc = 0x200;
    cpu.a = 0xa5;
    cpu.x = 2;
    cpu.y = 3;
    let mut bus = SpcBus::new();
    bus.trace = Some(PortTrace::default());
    bus.cpu_ports = [0x37, 0x91, 0x78, 0x20];
    bus.ram[0x200..0x203].copy_from_slice(&[opcode, operand, 0]);
    bus.write(0xfc, 1);
    bus.write(0xf1, 4);
    cpu.tick(&mut bus, 13);
    cpu.clock = 0;
    bus.sync_timers();
    (cpu, bus)
}

#[test]
fn opcode_handlers_resume_at_every_deadline() {
    for opcode in 0..=255 {
        let steps = opcode_steps(opcode);
        let length = steps.iter().sum::<usize>() as i64;
        let mut past_end = Spc700::new();
        past_end.opcode = opcode;
        past_end.step = steps.len() as u8;
        assert!(
            !past_end.valid(),
            "opcode {opcode:02x} accepted past last step"
        );
        for operand in [0xf4, 0xff] {
            for split in 1..=length {
                let (mut fast, mut bus) = fixture(opcode, operand);
                let (mut slow, mut other) = fixture(opcode, operand);
                for cycles in [split, length - split] {
                    fast.run(cycles, &mut bus);
                    run_single_cycles(&mut slow, &mut other, cycles);
                    let events = &bus.trace.as_ref().unwrap().events;
                    let context = || {
                        format!(
                            "opcode {opcode:02x} operand {operand:02x}, split {split}/{length}, run {cycles}: {fast:?}, ports {events:?}"
                        )
                    };
                    assert_eq!(fast, slow, "{}", context());
                    assert!(fast.valid(), "{}", context());
                    assert_eq!(bus.now, other.now, "{}", context());
                    assert_eq!(bus.dsp_clock, other.dsp_clock, "{}", context());
                    assert_eq!(bus.timers, other.timers, "{}", context());
                    assert_eq!(
                        events,
                        &other.trace.as_ref().unwrap().events,
                        "{}",
                        context()
                    );
                    if bus.ram != other.ram {
                        let addr = bus
                            .ram
                            .iter()
                            .zip(other.ram.iter())
                            .position(|(a, b)| a != b)
                            .unwrap();
                        panic!(
                            "{}: RAM ${addr:04x} = {:02x}, expected {:02x}",
                            context(),
                            bus.ram[addr],
                            other.ram[addr]
                        );
                    }
                }
                assert_eq!(fast.step, 0, "opcode {opcode:02x}, split {split}");
            }
        }
    }
}

#[test]
fn table_calls_select_descending_vectors_and_push_the_next_pc() {
    for vector in 0..16 {
        let (mut cpu, mut bus) = fixture(vector << 4 | 1, 0);
        let address = 0xffde - 2 * usize::from(vector);
        bus.ram[address..address + 2].copy_from_slice(&[0x34, 0x12]);
        cpu.run(8, &mut bus);
        assert_eq!((cpu.pc, cpu.sp, cpu.clock), (0x1234, 0xed, 0));
        assert_eq!(bus.ram[0x1ee..=0x1ef], [1, 2]);
    }
}

#[test]
fn flag_branches_wrap_from_the_end_of_the_instruction_and_charge_only_taken_edges() {
    for (clear, set, mask) in [
        (0x10, 0x30, N),
        (0x50, 0x70, V),
        (0x90, 0xb0, C),
        (0xd0, 0xf0, Z),
    ] {
        for (opcode, taken_when_set) in [(clear, false), (set, true)] {
            for psw in [mask, !mask] {
                for (start, displacement, target) in [(0xfffd, 0x7f, 0x007e), (0, 0x80, 0xff82)] {
                    let (mut cpu, mut bus) = fixture(0, 0);
                    cpu.psw = psw;
                    cpu.pc = start;
                    let index = usize::from(start);
                    bus.ram[index..index + 2].copy_from_slice(&[opcode, displacement]);
                    let taken = (psw == mask) == taken_when_set;
                    let next = if taken { target } else { start + 2 };
                    let cost = if taken { 4 } else { 2 };
                    cpu.run(1, &mut bus);
                    assert_eq!(
                        (cpu.pc, cpu.clock, cpu.psw),
                        (next, cost - 1, psw),
                        "{opcode:02x}"
                    );
                    cpu.run(cost - 1, &mut bus);
                    assert_eq!((cpu.pc, cpu.clock), (next, 0));
                    cpu.run(1, &mut bus); // NOP, even when the fetch wraps at $ffff.
                    assert_eq!((cpu.pc, cpu.clock), (next.wrapping_add(1), 1));
                }
            }
        }
    }
}

#[test]
fn dbnz_writes_before_fetching_the_displacement_and_preserves_flags() {
    // The counter aliases the displacement byte. The first branch must see
    // the decremented value, not the one present at instruction fetch.
    let (mut cpu, mut bus) = fixture(0x6e, 0x22);
    cpu.pc = 0x20;
    cpu.psw = N | Z | C;
    bus.ram[0x20..=0x22].copy_from_slice(&[0x6e, 0x22, 0xfe]);
    cpu.run(5, &mut bus);
    assert_eq!((cpu.pc, cpu.clock, bus.ram[0x22]), (0x20, 2, 0xfd));
    bus.ram[0x22] = 1;
    cpu.run(7, &mut bus);
    assert_eq!((cpu.pc, cpu.clock, bus.ram[0x22]), (0x23, 0, 0));
    assert_eq!(cpu.psw, N | Z | C);
}

#[test]
fn calls_wrap_the_stack_and_return_to_the_first_unfetched_byte() {
    for (opcode, target, next, cost) in [(0x3f, 0x1234, 0x203_u16, 8), (0x4f, 0xff34, 0x202, 6)] {
        let (mut cpu, mut bus) = fixture(opcode, 0x34);
        bus.ram[0x202] = 0x12;
        bus.ram[usize::from(target)] = 0x6f; // RET
        bus.ram[usize::from(next)] = 0xbc; // INC A
        cpu.sp = 0;
        cpu.run(1, &mut bus);
        assert_eq!((cpu.pc, cpu.sp, cpu.clock), (target, 0xfe, cost - 1));
        assert_eq!([bus.ram[0x1ff], bus.ram[0x100]], next.to_le_bytes());
        cpu.run(cost, &mut bus);
        assert_eq!((cpu.pc, cpu.sp, cpu.clock), (next, 0, 4));
        cpu.run(6, &mut bus);
        assert_eq!((cpu.pc, cpu.a, cpu.clock), (next + 1, 0xa6, 0));
    }
}

#[test]
fn brk_stacks_original_status_and_reti_restores_it_before_the_next_branch() {
    let (mut cpu, mut bus) = fixture(0x0f, 0xb0); // BRK; BCS +3
    bus.ram[0x202] = 3;
    bus.ram[0xffde..=0xffdf].copy_from_slice(&[0x80, 0x34]);
    bus.ram[0x3480..=0x3481].copy_from_slice(&[0x60, 0x7f]); // CLRC; RETI
    cpu.psw = I | C;
    cpu.run(8, &mut bus);
    assert_eq!((cpu.pc, cpu.psw, cpu.sp), (0x3480, B | C, 0xec));
    assert_eq!(bus.ram[0x1ed..=0x1ef], [I | C, 1, 2]);
    cpu.run(2, &mut bus);
    assert_eq!(cpu.psw, B);
    cpu.run(6, &mut bus);
    assert_eq!((cpu.pc, cpu.psw, cpu.sp), (0x201, I | C, 0xef));
    cpu.run(2, &mut bus);
    assert_eq!((cpu.pc, cpu.clock), (0x206, 2));
}

#[test]
fn port_write_during_branch_overshoot_is_seen_only_on_the_next_iteration() {
    let mut apu = crate::apu::Apu::new(false);
    apu.smp.pc = 0x200;
    apu.bus.trace = Some(PortTrace::default());
    // CBNE $f4,-3; MOV A,$f5. At these NTSC deadlines 21 master clocks
    // per cycle round down to the indicated whole SPC cycle counts.
    apu.bus.ram[0x200..0x205].copy_from_slice(&[0x2e, 0xf4, 0xfd, 0xe4, 0xf5]);
    apu.bus.cpu_write_port(0, 1);
    apu.execute(21); // Due one cycle, but a taken CBNE completes all seven.
    assert_eq!(
        (apu.smp.pc, apu.smp.clock, apu.bus.dsp_clock),
        (0x200, 6, 7)
    );
    apu.bus.cpu_write_port(0, 0);
    apu.end_scanline(147);
    assert_eq!((apu.smp.clock, apu.bus.dsp_clock), (0, 0));
    apu.execute(168); // Untaken CBNE takes five cycles.
    assert_eq!(
        (apu.smp.pc, apu.smp.clock, apu.bus.dsp_clock),
        (0x203, 4, 5)
    );
    apu.execute(273); // MOV fetched its operand, not the port value.
    assert_eq!((apu.smp.pc, apu.smp.step), (0x205, 1));
    apu.bus.cpu_write_port(1, 0x42);
    apu.execute(315);
    assert_eq!((apu.smp.a, apu.smp.clock, apu.bus.dsp_clock), (0x42, 0, 8));
    assert_eq!(
        apu.bus.trace.unwrap().events,
        [
            (3, false, 0xf4, 1),
            (10, false, 0xf4, 0),
            (15, false, 0xf5, 0x42),
        ]
    );
}

#[test]
fn sleep_and_stop_refetch_on_the_next_due_cycle_while_timers_and_dsp_advance() {
    for opcode in [0xef, 0xff] {
        let (mut cpu, mut bus) = fixture(opcode, 0);
        // Fetch instructions from the incoming port so each retry is visible.
        cpu.pc = 0xf4;
        bus.cpu_write_port(0, opcode);
        cpu.run(4, &mut bus);
        assert_eq!((cpu.pc, cpu.clock, bus.dsp_clock), (0xf4, 2, 19));
        assert_eq!(bus.read(0xff), 1);
        bus.sync_dsp();
        bus.cpu_write_port(0, 0xbc); // INC A
        cpu.run(2, &mut bus);
        assert_eq!((cpu.pc, cpu.a, bus.dsp_clock), (0xf4, 0xa5, 0));
        cpu.run(1, &mut bus);
        assert_eq!((cpu.pc, cpu.a, bus.dsp_clock), (0xf5, 0xa6, 2));
        assert_eq!(
            bus.trace.unwrap().events,
            [
                (14, false, 0xf4, opcode),
                (17, false, 0xf4, opcode),
                (20, false, 0xf4, 0xbc),
            ]
        );
    }
}

fn byte_nz(value: u8) -> u8 {
    match value {
        0 => Z,
        0x80.. => N,
        _ => 0,
    }
}

#[test]
fn byte_arithmetic_matches_wide_signed_and_unsigned_ranges() {
    let (mut cpu, mut bus) = fixture(0, 0);
    for (a, b, psw) in retroflux_cpu::byte_cases([0, 0xff]) {
        let carry = i16::from(psw & C);
        let borrow = 1 - carry;
        let (x, y) = (i16::from(a), i16::from(b));
        let (sx, sy) = (i16::from(a as i8), i16::from(b as i8));
        for (opcode, wide, signed, half) in [
            (
                0x88,
                x + y + carry,
                sx + sy + carry,
                (x & 15) + (y & 15) + carry >= 16,
            ),
            (
                0xa8,
                x - y - borrow,
                sx - sy - borrow,
                (x & 15) >= (y & 15) + borrow,
            ),
        ] {
            cpu.pc = 0x200;
            cpu.a = a;
            cpu.psw = psw;
            bus.ram[0x200..0x202].copy_from_slice(&[opcode, b]);
            cpu.run(2, &mut bus);
            let result = wide as u8;
            let carry_out = if opcode == 0x88 {
                wide > 255
            } else {
                wide >= 0
            };
            let expected = (psw & (P | B | I))
                | byte_nz(result)
                | if half { H } else { 0 }
                | if i8::try_from(signed).is_err() { V } else { 0 }
                | if carry_out { C } else { 0 };
            assert_eq!(
                (cpu.a, cpu.psw),
                (result, expected),
                "{opcode:02x}: {a:02x} {b:02x} psw={psw:02x}"
            );
        }
    }
}

#[test]
fn word_arithmetic_uses_bit_eleven_for_half_carry_and_ignores_carry_in() {
    for (opcode, left, right, result, flags) in [
        (0x7a, 0x00ff, 1, 0x0100, 0),
        (0x7a, 0x0fff, 1, 0x1000, H),
        (0x7a, 0x7fff, 1, 0x8000, N | V | H),
        (0x7a, 0x8000, 0x8000, 0, Z | V | C),
        (0x7a, 0xffff, 2, 1, H | C),
        (0x9a, 0x0100, 1, 0x00ff, H | C),
        (0x9a, 0x1000, 1, 0x0fff, C),
        (0x9a, 0x8000, 1, 0x7fff, V | C),
        (0x9a, 0, 1, 0xffff, N),
        (0x9a, 0xffff, 0xffff, 0, Z | H | C),
        (0x5a, 0, 1, 0, N),
        (0x5a, 1, 1, 1, Z | C),
        (0x5a, 0xffff, 0, 0xffff, N | C),
    ] {
        for psw in [0, 0xff] {
            let (mut cpu, mut bus) = fixture(opcode, 0x20);
            cpu.psw = psw;
            [cpu.a, cpu.y] = u16::to_le_bytes(left);
            let address = if psw & P == 0 { 0x20 } else { 0x120 };
            bus.ram[address..address + 2].copy_from_slice(&u16::to_le_bytes(right));
            let compare = opcode == 0x5a;
            cpu.run(if compare { 4 } else { 5 }, &mut bus);
            let preserved = if compare {
                P | B | I | V | H
            } else {
                P | B | I
            };
            assert_eq!(
                (cpu.ya(), cpu.psw),
                (result, flags | (psw & preserved)),
                "{opcode:02x}: {left:04x} {right:04x}"
            );
        }
    }
}

#[test]
fn recorded_word_arithmetic_rebinds_ya_and_memory_across_carry_boundaries() {
    use retroflux_cpu::{Sum, operand_cases, record::Expr};

    let values = [0u16, 1, 0xff, 0x100, 0xfff, 0x1000, 0x7fff, 0x8000, 0xffff];
    for (opcode, subtract) in [(0x7a, false), (0x9a, true)] {
        let plan = super::word_sum(Expr::Input(0), Expr::Input(1), subtract);
        let (mut cpu, mut bus) = fixture(opcode, 0x20);
        for (ya, memory, psw) in operand_cases(values, [0, C | V | H | I]) {
            let combine = |a: i32, b: i32| if subtract { a - b } else { a + b };
            let wide = combine(i32::from(ya), i32::from(memory));
            let signed = combine(i32::from(ya as i16), i32::from(memory as i16));
            let low = combine(i32::from(ya % 4096), i32::from(memory % 4096));
            let expected = Sum {
                value: wide as u16,
                low_carry: if subtract { low >= 0 } else { low >= 4096 },
                carry: if subtract { wide >= 0 } else { wide > 65535 },
                overflow: i16::try_from(signed).is_err(),
            };
            let read = |index| [ya, memory][index];
            let recorded = Sum {
                value: plan.value.eval(read),
                low_carry: plan.low_carry.eval(read),
                carry: plan.carry.eval(read),
                overflow: plan.overflow.eval(read),
            };
            assert_eq!(
                recorded, expected,
                "{opcode:02x}: YA={ya:04x} dp={memory:04x}"
            );

            cpu.pc = 0x200;
            [cpu.a, cpu.y] = ya.to_le_bytes();
            cpu.psw = psw;
            bus.ram[0x20..0x22].copy_from_slice(&memory.to_le_bytes());
            cpu.run(5, &mut bus);
            let nz = match expected.value {
                0 => Z,
                0x8000.. => N,
                _ => 0,
            };
            let flags = (psw & I)
                | nz
                | if expected.overflow { V } else { 0 }
                | if expected.low_carry { H } else { 0 }
                | if expected.carry { C } else { 0 };
            assert_eq!(
                (cpu.ya(), cpu.psw),
                (expected.value, flags),
                "{opcode:02x}: YA={ya:04x} dp={memory:04x} psw={psw:02x}"
            );
        }
    }
}

#[test]
fn div_distinguishes_overflow_from_the_nine_bit_limit_and_handles_zero() {
    // YA, X, quotient, remainder, affected flags. V sets at Y=X, but
    // the nonstandard quotient starts only at Y=2X (including X=0).
    for (ya, x, a, y, flags) in [
        (0x0207u16, 3, 0xad, 0, N),
        (0x0fff, 0x10, 0xff, 0x0f, N | H),
        (0x1001, 0x10, 0, 1, Z | V | H),
        (0x1023, 0x0f, 0x13, 6, V),
        (0x1fff, 0x10, 0xff, 0x0f, N | V | H),
        (0x2000, 0x10, 0xff, 0x10, N | V | H),
        (0x20f1, 0x10, 0xfe, 0x11, N | V | H),
        (0x00ff, 0, 0xff, 0xff, N | V | H),
        (0xff42, 0, 0, 0x42, Z | V | H),
    ] {
        for psw in [0, 0xff] {
            let (mut cpu, mut bus) = fixture(0x9e, 0);
            [cpu.a, cpu.y] = ya.to_le_bytes();
            cpu.x = x;
            cpu.psw = psw;
            cpu.run(1, &mut bus);
            assert_eq!(
                (cpu.a, cpu.y, cpu.x, cpu.psw, cpu.pc, cpu.clock),
                (a, y, x, flags | (psw & (P | B | I | C)), 0x201, 11),
                "DIV YA={ya:04x} X={x:02x} psw={psw:02x}"
            );
        }
    }
}

#[test]
fn decimal_adjust_preserves_half_carry_and_handles_invalid_digits() {
    for (opcode, a, input, result, carry) in [
        (0xdf, 0x99, 0, 0x99, 0),
        (0xdf, 0x9a, 0, 0, C),
        (0xdf, 0x12, C, 0x72, C),
        (0xdf, 0x12, H, 0x18, 0),
        (0xdf, 0xff, H | C, 0x65, C),
        (0xbe, 0x99, H | C, 0x99, C),
        (0xbe, 0x9a, H | C, 0x34, 0),
        (0xbe, 0x12, H, 0xb2, 0),
        (0xbe, 0x12, C, 0x0c, C),
        (0xbe, 0, 0, 0x9a, 0),
    ] {
        let (mut cpu, mut bus) = fixture(opcode, 0);
        cpu.a = a;
        cpu.psw = input | V | P | B | I | N | Z;
        cpu.run(3, &mut bus);
        let flags = V | P | B | I | (input & H) | carry | byte_nz(result);
        assert_eq!((cpu.a, cpu.psw), (result, flags), "{opcode:02x}: {a:02x}");
    }
}

#[test]
fn indirect_pointer_wraps_in_the_selected_page_before_absolute_indexing() {
    // (opcode, operand, Y-indexed, store). X=2 makes $fd+X land at $ff.
    for (opcode, operand, indexed_y, store) in [
        (0x07, 0xfd, false, false), // OR A,[dp+X]
        (0x17, 0xff, true, false),  // OR A,[dp]+Y
        (0xe7, 0xfd, false, false),
        (0xf7, 0xff, true, false),
        (0xc7, 0xfd, false, true),
        (0xd7, 0xff, true, true),
    ] {
        for page in [0, P] {
            let (mut cpu, mut bus) = fixture(opcode, operand);
            cpu.psw = page;
            cpu.a = if store { 0xa5 } else { 0 };
            // Page zero's $ff is a read-to-clear timer, not RAM.
            bus.timers[2].enable = false;
            bus.timers[2].stage3 = 0x0e;
            bus.ram[0x1ff] = 0xfe;
            bus.ram[0] = 0x31;
            bus.ram[0x100] = 0x42;
            let base = if page == 0 { 0x310e } else { 0x42fe };
            let target = base + if indexed_y { 3 } else { 0 };
            bus.ram[target] = 0x59;
            run_single_cycles(&mut cpu, &mut bus, if store { 7 } else { 6 });
            assert_eq!((cpu.step, cpu.clock), (0, 0));
            let value = if store { bus.ram[target] } else { cpu.a };
            assert_eq!(
                value,
                if store { 0xa5 } else { 0x59 },
                "{opcode:02x}, P={page}"
            );
            assert_eq!(bus.timers[2].stage3, if page == 0 { 0 } else { 0x0e });
        }
    }
}

#[test]
fn indirect_stores_latch_each_pointer_byte_then_dummy_read_before_writing() {
    // [dp+X] idles before the pointer fetch; [dp]+Y idles after it.
    for (opcode, operand, low, first) in [(0xc7, 0xf2, 0xf4, 4u8), (0xd7, 0xf4, 0xf1, 3)] {
        let (mut cpu, mut bus) = fixture(opcode, operand);
        bus.cpu_ports[0] = low;
        cpu.run(i64::from(first), &mut bus);
        // The pointer low byte has been consumed. The dummy read sees new data.
        bus.cpu_ports[0] = 0x66;
        bus.cpu_ports[1] = 0;
        run_single_cycles(&mut cpu, &mut bus, 7 - i64::from(first));
        assert_eq!(
            bus.trace.unwrap().events,
            [
                (13 + u64::from(first), false, 0xf4, low),
                (14 + u64::from(first), false, 0xf5, 0),
                (19, false, 0xf4, 0x66),
                (20, true, 0xf4, 0xa5),
            ],
            "opcode {opcode:02x}"
        );
    }
}

#[test]
fn absolute_jump_pointer_crosses_pages_and_wraps_at_end_of_ram() {
    for base in [0x00fdu16, 0xfffd] {
        let [lo, hi] = base.to_le_bytes();
        let (mut cpu, mut bus) = fixture(0x1f, lo);
        bus.ram[0x202] = hi;
        // X=2. The low byte at $00ff is the timer output, not RAM.
        bus.timers[2].enable = false;
        bus.timers[2].stage3 = 9;
        bus.ram[0xffff] = 9;
        bus.ram[0x100] = 0x31;
        bus.ram[0] = 0x42;
        cpu.run(6, &mut bus);
        assert_eq!(cpu.pc, if hi == 0 { 0x3109 } else { 0x4209 });
    }
}

#[test]
fn word_accesses_preserve_idle_dummy_and_interleaved_write_cycles() {
    let low = (16, false, 0xf4, 0x37);
    let high = |cycle| (cycle, false, 0xf5, 0x91);
    for (opcode, cycles, events) in [
        (0x5a, 4, vec![low, high(17)]), // CMPW
        (0x7a, 5, vec![low, high(18)]), // ADDW
        (0x9a, 5, vec![low, high(18)]), // SUBW
        (0xba, 5, vec![low, high(18)]), // MOVW YA,dp
        (
            0xda,
            5,
            vec![low, (17, true, 0xf4, 0xa5), (18, true, 0xf5, 3)],
        ),
        (
            0x1a,
            6,
            vec![
                low,
                (17, true, 0xf4, 0x36),
                high(18),
                (19, true, 0xf5, 0x91),
            ],
        ),
        (
            0x3a,
            6,
            vec![
                low,
                (17, true, 0xf4, 0x38),
                high(18),
                (19, true, 0xf5, 0x91),
            ],
        ),
    ] {
        let (mut cpu, mut bus) = fixture(opcode, 0xf4);
        run_single_cycles(&mut cpu, &mut bus, cycles);
        assert_eq!((cpu.clock, cpu.step), (0, 0));
        assert_eq!(bus.trace.unwrap().events, events, "opcode {opcode:02x}");
    }
}

#[test]
fn relocated_word_accesses_wrap_within_page_one() {
    let (mut cpu, mut bus) = fixture(0xda, 0xff);
    cpu.psw = P;
    cpu.a = 0xff;
    bus.ram[0x202..0x206].copy_from_slice(&[0x3a, 0xff, 0xba, 0xff]);
    cpu.run(5, &mut bus); // MOVW dp,YA
    assert_eq!((bus.ram[0x1ff], bus.ram[0x100]), (0xff, 3));
    cpu.run(6, &mut bus); // INCW dp
    assert_eq!((bus.ram[0x1ff], bus.ram[0x100]), (0, 4));
    cpu.run(5, &mut bus); // MOVW YA,dp
    assert_eq!((cpu.a, cpu.y, cpu.psw), (0, 4, P));
    assert_eq!(bus.ram[0x200], 0xda);
}

#[test]
fn direct_page_pairs_read_source_first_and_compare_never_writes() {
    for (opcode, result) in [
        (0x09, Some(0xb7)), // OR
        (0x29, Some(0x11)), // AND
        (0x49, Some(0xa6)), // EOR
        (0x69, None),       // CMP
        (0x89, Some(0xc8)), // ADC with carry clear
        (0xa9, Some(0x59)), // SBC with borrow
    ] {
        let (mut cpu, mut bus) = fixture(opcode, 0xf4);
        bus.ram[0x202] = 0xf5;
        cpu.run(1, &mut bus);
        assert_eq!((cpu.pc, cpu.clock, cpu.step), (0x203, 5, 0));
        let mut events = vec![(16, false, 0xf4, 0x37), (18, false, 0xf5, 0x91)];
        if let Some(value) = result {
            events.push((19, true, 0xf5, value));
        } else {
            assert_eq!(cpu.psw, super::C);
        }
        assert_eq!(bus.trace.unwrap().events, events, "opcode {opcode:02x}");
    }
}

#[test]
fn aliased_memory_operands_still_read_the_timer_twice() {
    for (opcode, cycles) in [(0x69, 6), (0x79, 5)] {
        // CMP dp,dp and CMP (X),(Y)
        for page in [0, P] {
            let (mut cpu, mut bus) = fixture(opcode, 0xff);
            cpu.psw = page;
            cpu.x = 0xff;
            cpu.y = 0xff;
            bus.ram[0x202] = 0xff;
            bus.ram[0x1ff] = 7;
            bus.timers[2].enable = false;
            bus.timers[2].stage3 = 7;
            cpu.run(cycles, &mut bus);
            // The first timer read clears it, so CMP sees 0 - 7. In page
            // one both accesses go to ordinary RAM and compare equal.
            assert_eq!(cpu.psw, if page == 0 { N } else { P | Z | C });
            assert_eq!(bus.timers[2].stage3, if page == 0 { 0 } else { 7 });
        }
    }
}

#[test]
fn compare_immediate_and_xy_idle_in_place_of_the_write() {
    for opcode in [0x78, 0x79] {
        let (mut cpu, mut bus) = fixture(opcode, 0x37);
        cpu.x = 0xf5;
        cpu.y = 0xf4;
        bus.ram[0x202] = 0xf5;
        cpu.run(5, &mut bus);
        assert_eq!((cpu.psw, cpu.clock), (super::C, 0));
        let reads = [(16, false, 0xf4, 0x37), (17, false, 0xf5, 0x91)];
        let start = usize::from(opcode == 0x78);
        assert_eq!(bus.trace.unwrap().events, reads[start..]);
    }
}

#[test]
fn direct_page_copy_latches_source_before_fetching_destination() {
    let (mut cpu, mut bus) = fixture(0xfa, 0xf4);
    cpu.run(2, &mut bus);
    assert_eq!((cpu.pc, cpu.step), (0x202, 1));
    assert!(bus.trace.as_ref().unwrap().events.is_empty());
    cpu.run(1, &mut bus);
    bus.cpu_ports[0] = 0;
    bus.ram[0x202] = 0xf5;
    cpu.run(1, &mut bus);
    assert_eq!((cpu.pc, cpu.step), (0x203, 3));
    bus.ram[0x202] = 0;
    cpu.run(1, &mut bus);
    assert_eq!(
        bus.trace.unwrap().events,
        [(16, false, 0xf4, 0x37), (18, true, 0xf5, 0x37)]
    );
}

#[test]
fn shifts_and_rotates_distinguish_incoming_and_outgoing_carry() {
    let (mut cpu, mut bus) = fixture(0, 0);
    for a in 0..=u8::MAX {
        for carry in [0, C] {
            for (opcode, result, outgoing) in [
                (0x1c, a.wrapping_mul(2), a >= 128),
                (0x3c, a.wrapping_mul(2) + carry, a >= 128),
                (0x5c, a / 2, a % 2 == 1),
                (0x7c, a / 2 + carry * 128, a % 2 == 1),
            ] {
                cpu.pc = 0x200;
                cpu.a = a;
                cpu.psw = !C | carry;
                bus.ram[0x200] = opcode;
                cpu.run(2, &mut bus);
                let flags = V | P | B | H | I | byte_nz(result) | u8::from(outgoing);
                assert_eq!(
                    (cpu.a, cpu.psw),
                    (result, flags),
                    "{opcode:02x}: {a:02x} carry={carry}"
                );
            }
        }
    }
}

#[test]
fn absolute_bit_operations_update_only_carry_or_the_selected_bit() {
    for bit in 0..8 {
        let mask = 1 << bit;
        for carry in [false, true] {
            for set in [false, true] {
                for (opcode, cycles, new_carry, new_bit) in [
                    (0x0a, 5, carry || set, set),
                    (0x2a, 5, carry || !set, set),
                    (0x4a, 4, carry && set, set),
                    (0x6a, 4, carry && !set, set),
                    (0x8a, 5, carry ^ set, set),
                    (0xaa, 4, set, set),
                    (0xca, 6, carry, carry),
                    (0xea, 5, carry, !set),
                ] {
                    let (mut cpu, mut bus) = fixture(opcode, 0x45);
                    bus.ram[0x202] = bit << 5 | 0x13;
                    bus.ram[0x1345] = if set { mask } else { !mask };
                    cpu.psw = !C | u8::from(carry);
                    cpu.run(cycles, &mut bus);
                    let expected = (if set { 0 } else { !mask }) | if new_bit { mask } else { 0 };
                    assert_eq!(
                        (cpu.psw, bus.ram[0x1345]),
                        (!C | u8::from(new_carry), expected),
                        "{opcode:02x}: bit={bit} set={set} carry={carry}"
                    );
                }
            }
        }
    }
}

#[test]
fn direct_bit_selectors_and_polarity_cover_both_ends_of_the_byte() {
    for bit in 0..8 {
        let mask = 1 << bit;
        for (base, input, output) in [(0x02, 0, mask), (0x12, 0xff, !mask)] {
            let (mut cpu, mut bus) = fixture(base | bit << 5, 0x20);
            bus.ram[0x20] = input;
            cpu.run(4, &mut bus);
            assert_eq!(bus.ram[0x20], output);
        }
        for (base, input) in [(0x03, mask), (0x13, !mask)] {
            let (mut cpu, mut bus) = fixture(base | bit << 5, 0x20);
            bus.ram[0x20] = input;
            bus.ram[0x202] = 0xfd;
            cpu.run(5, &mut bus);
            assert_eq!((cpu.pc, cpu.clock), (0x200, 2));
        }
    }
}

#[test]
fn timer_sync_precedes_mmio_side_effects_even_across_dsp_catch_up() {
    let mut cpu = Spc700::new();
    let mut bus = SpcBus::new();
    bus.write(0xfc, 1);
    cpu.tick(&mut bus, 16);
    bus.write(0xf1, 4); // First pulse occurs while still disabled.
    cpu.tick(&mut bus, 9);
    bus.read(0xf3); // DSP clock resets; prescaler phase must survive.
    cpu.tick(&mut bus, 7);
    bus.write(0xfc, 2); // Second pulse still uses the old target.
    cpu.tick(&mut bus, 16);
    assert_eq!(bus.read(0xff), 1);
    assert_eq!(bus.read(0xff), 0);
    cpu.tick(&mut bus, 16);
    assert_eq!(bus.read(0xff), 1);
}

#[test]
fn mixed_mmio_deadlines_match_single_cycles() {
    use crate::state::Field;
    use retroflux_state::Writer;

    fn program() -> (Spc700, SpcBus) {
        let (cpu, mut bus) = fixture(0, 0);
        let code = [
            0xe4, 0xf4, // MOV A, incoming port
            0xc4, 0xfc, // vary timer 2 target while running
            0xe4, 0xff, // read and clear timer 2
            0xc4, 0xf5, // publish count
            0xab, 0x10, // INC direct RAM
            0xe4, 0xf3, // DSP read catches up the shared clock
            0x2f, 0xf2, // BRA to start
        ];
        bus.ram[0x200..0x200 + code.len()].copy_from_slice(&code);
        (cpu, bus)
    }
    let (mut fast, mut bus) = program();
    let (mut slow, mut other) = program();
    let mut left = vec![0; SpcBus::SIZE];
    let mut right = left.clone();
    let mut seed = 0x5a17_u32;
    for slice in 0..512 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let cycles = i64::from((seed >> 24) % 97);
        for b in [&mut bus, &mut other] {
            b.cpu_ports[0] = (seed >> 12) as u8 & 7;
        }
        fast.run(cycles, &mut bus);
        run_single_cycles(&mut slow, &mut other, cycles);
        assert_eq!(fast, slow, "slice {slice}");
        assert_eq!(bus.now, other.now);
        assert_eq!(
            bus.trace.as_ref().unwrap().events,
            other.trace.as_ref().unwrap().events
        );
        bus.save(&mut Writer::new(&mut left)).unwrap();
        other.save(&mut Writer::new(&mut right)).unwrap();
        assert!(left == right, "bus state at slice {slice}");
        bus.dsp
            .drain_samples(|left| other.dsp.drain_samples(|right| assert_eq!(left, right)));
    }
    assert!(bus.trace.unwrap().events.len() > 100);
}

#[test]
fn timer_polling_matches_single_cycles_at_every_deadline() {
    for code in [&[0xe4, 0xff, 0xf0, 0xfc][..], &[0xec, 0xfd, 0, 0xf0, 0xfb]] {
        for (enabled, target) in [(0, 0), (5, 1), (5, 4), (5, 0)] {
            let setup = || {
                let (cpu, mut bus) = fixture(code[0], code[1]);
                bus.ram[0x200..0x200 + code.len()].copy_from_slice(code);
                bus.write(0xfa, target);
                bus.write(0xfc, target);
                bus.write(0xf1, enabled);
                (cpu, bus)
            };
            for cycles in 1..=150 {
                let (mut fast, mut bus) = setup();
                let (mut slow, mut other) = setup();
                fast.run(cycles, &mut bus);
                run_single_cycles(&mut slow, &mut other, cycles);
                assert_eq!(fast, slow, "cycles {cycles}, target {target}");
                assert_eq!(bus.now, other.now);
                assert_eq!(bus.dsp_clock, other.dsp_clock);
                assert_eq!(bus.timers, other.timers);
            }
        }
    }
}

#[test]
fn long_timer_poll_suspends_after_address_fetch_before_reading_new_output() {
    let (mut cpu, mut bus) = fixture(0xec, 0xfd); // MOV Y,!$00fd
    bus.ram[0x203..0x205].copy_from_slice(&[0xf0, 0xfb]); // BEQ -5
    bus.write(0xfa, 4);
    bus.write(0xf1, 1);

    // The fixture starts at cycle 13. Timer 0 first matches at cycle 512,
    // after 62 eight-cycle laps and the next MOV's three fetches. This is
    // beyond one u8-sized batch, and the timer read is still pending.
    cpu.run(62 * 8 + 3, &mut bus);
    assert_eq!(
        (bus.now, cpu.pc, cpu.step, cpu.y, cpu.psw),
        (512, 0x203, 1, 0, Z)
    );
    assert_eq!(bus.timers[0].stage3, 1);

    cpu.run(1, &mut bus);
    assert_eq!((bus.now, cpu.step, cpu.y, cpu.psw), (513, 0, 1, 0));
    assert_eq!(bus.timers[0].stage3, 0);
    cpu.run(2, &mut bus);
    assert_eq!((bus.now, cpu.pc, cpu.clock), (515, 0x205, 0));
}

#[test]
fn relocated_direct_page_reads_ram_instead_of_a_timer() {
    let (mut cpu, mut bus) = fixture(0xe4, 0xfe);
    bus.ram[0x202..0x204].copy_from_slice(&[0xf0, 0xfc]);
    bus.ram[0x1fe] = 42;
    cpu.psw |= super::P | super::Z;
    cpu.pc = 0x202;
    cpu.run(11, &mut bus);
    assert_eq!(cpu.a, 42);
    assert_eq!(cpu.pc, 0x205);
}

#[cfg(all(feature = "profile", not(feature = "trace")))]
#[test]
fn entering_a_timer_loop_at_beq_executes_mov_before_folding() {
    let (mut cpu, mut bus) = fixture(0xe4, 0xff);
    bus.ram[0x202..0x204].copy_from_slice(&[0xf0, 0xfc]);
    bus.write(0xf1, 0);
    cpu.pc = 0x202;
    cpu.psw = N | Z;
    crate::profile::reset();
    cpu.run(4 + 3 * 7, &mut bus);
    let counts = crate::profile::take_summary();
    assert_eq!(counts["dist.spc700.backedge_activity.executed"], 2);
    assert_eq!(counts["dist.spc700.backedge_activity.folded"], 2);
    assert_eq!(
        (cpu.pc, cpu.a, cpu.psw, cpu.dp, cpu.rd),
        (0x200, 0, Z, 0xff, 0xfc)
    );
}

#[cfg(feature = "profile")]
#[test]
fn profile_timer_polling_counts_all_fetches_and_reads() {
    for (code, period, pattern, opcode) in [
        (&[0xe4, 0xff, 0xf0, 0xfc][..], 7, "mov_dp", "e4"),
        (&[0xec, 0xfd, 0, 0xf0, 0xfb], 8, "mov_abs", "ec"),
    ] {
        let (mut cpu, mut bus) = fixture(0, 0);
        bus.ram[0x200..0x200 + code.len()].copy_from_slice(code);
        bus.write(0xf1, 0);
        crate::profile::reset();
        cpu.run(9 * period, &mut bus);
        let counts = crate::profile::take();
        assert_eq!(counts[format!("spc700.opcode.{opcode}").as_str()], 9);
        assert_eq!(counts["spc700.opcode.f0"], 9);
        assert_eq!(counts["spc700.cycles"], 9 * period as u64);
        assert_eq!(counts["spc700.bus_read_bytes"], 9 * (period as u64 - 2));
        assert_eq!(
            counts[format!("dist.spc700.backedge_pattern.{pattern}").as_str()],
            9
        );
        assert_eq!(counts["dist.spc700.backedge_target.timer"], 9);
        let folded = if cfg!(feature = "trace") { 0 } else { 8 };
        assert_eq!(counts["dist.spc700.backedge_activity.folded"], folded);
        assert_eq!(counts["dist.spc700.backedge_activity.executed"], 9 - folded);
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_spc_backedges_follow_direct_page_and_branch_type() {
    for (code, cycles, edges, ports) in [
        (&[0xe4, 0xff, 0xf0, 0xfc][..], 7, 1, 0), // MOV A,dp with page one
        (&[0xec, 0xf4, 0, 0xd0, 0xfb], 8, 1, 1),  // MOV Y,abs; BNE
        (&[0x00, 0xfe, 0xfd], 8, 1, 0),           // NOP; DBNZ Y
        (&[0x00, 0x2f, 0xfd], 6, 0, 0),           // NOP; BRA
    ] {
        let (mut cpu, mut bus) = fixture(0, 0);
        cpu.psw |= super::P;
        bus.ram[0x200..0x200 + code.len()].copy_from_slice(code);
        bus.ram[0x1ff] = 0;
        crate::profile::reset();
        cpu.run(cycles, &mut bus);
        let counts = crate::profile::take_summary();
        assert_eq!(counts["dist.spc700.backedge_target.timer"], 0);
        assert_eq!(counts["dist.spc700.backedge_target.port"], ports);
        assert_eq!(counts["dist.spc700.backedge_target.other"], edges - ports);
        assert_eq!(counts["dist.spc700.backedge_activity.executed"], edges);
        assert_eq!(counts["dist.spc700.backedge_pattern.mov_abs"], ports);
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_counts_fetch_but_not_resume() {
    let (mut cpu, mut bus) = fixture(0xfa, 0x20);
    crate::profile::reset();
    cpu.run(1, &mut bus);
    let first = crate::profile::take();
    assert_eq!(first["spc700.instructions"], 1);
    assert_eq!(first["spc700.opcode.fa"], 1);
    cpu.run(4, &mut bus);
    let rest = crate::profile::take();
    assert_eq!(rest["spc700.instructions"], 0);
    assert_eq!(
        first["spc700.bus_read_bytes"] + rest["spc700.bus_read_bytes"],
        4
    );
    assert_eq!(rest["spc700.bus_write_bytes"], 1);
    assert_eq!(first["spc700.cycles"] + rest["spc700.cycles"], 5);
}
