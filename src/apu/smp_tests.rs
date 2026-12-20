use super::{PROGRAMS, Spc700, SpcBus, Timer, opcode_steps};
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

// Interpret one original micro-program step at a time, independent of the
// generated handlers' control flow. Synchronize timers after every access.
fn interpret(cpu: &mut Spc700, bus: &mut SpcBus, cycles: i64) {
    cpu.clock -= cycles;
    while cpu.clock < 0 {
        if cpu.step == 0 {
            cpu.tick(bus, 1);
            cpu.opcode = bus.read(cpu.pc);
            cpu.pc = cpu.pc.wrapping_add(1);
            bus.sync_timers();
        }
        let steps = PROGRAMS[usize::from(cpu.opcode)].steps;
        for &op in steps[usize::from(cpu.step)] {
            cpu.execute(op, bus);
            bus.sync_timers();
        }
        cpu.step += 1;
        if usize::from(cpu.step) == steps.len() {
            cpu.step = 0;
        }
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
fn opcode_handlers_match_interpreter_at_every_deadline() {
    for opcode in 0..=255 {
        let length = opcode_steps(opcode).iter().sum::<usize>() as i64;
        for operand in [0xf4, 0xff] {
            for split in 1..=length {
                let (mut fast, mut bus) = fixture(opcode, operand);
                let (mut slow, mut other) = fixture(opcode, operand);
                for cycles in [split, length - split] {
                    fast.run(cycles, &mut bus);
                    interpret(&mut slow, &mut other, cycles);
                    assert_eq!(fast, slow, "opcode {opcode:02x}, split {split}");
                    assert_eq!(bus.now, other.now);
                    assert_eq!(bus.dsp_clock, other.dsp_clock);
                    assert_eq!(bus.timers, other.timers);
                    assert_eq!(
                        bus.trace.as_ref().unwrap().events,
                        other.trace.as_ref().unwrap().events
                    );
                    assert!(bus.ram == other.ram, "opcode {opcode:02x}, split {split}");
                }
            }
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
fn generated_handlers_match_interpreter_across_mixed_mmio_deadlines() {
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
        interpret(&mut slow, &mut other, cycles);
        assert_eq!(fast, slow, "slice {slice}");
        assert_eq!(bus.now, other.now);
        assert_eq!(
            bus.trace.as_ref().unwrap().events,
            other.trace.as_ref().unwrap().events
        );
        bus.save(&mut Writer::new(&mut left)).unwrap();
        other.save(&mut Writer::new(&mut right)).unwrap();
        assert!(left == right, "bus state at slice {slice}");
        assert_eq!(bus.dsp.take_samples(), other.dsp.take_samples());
    }
    assert!(bus.trace.unwrap().events.len() > 100);
}

#[test]
fn timer_polling_matches_interpreter_at_every_deadline() {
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
                interpret(&mut slow, &mut other, cycles);
                assert_eq!(fast, slow, "cycles {cycles}, target {target}");
                assert_eq!(bus.now, other.now);
                assert_eq!(bus.dsp_clock, other.dsp_clock);
                assert_eq!(bus.timers, other.timers);
            }
        }
    }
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
