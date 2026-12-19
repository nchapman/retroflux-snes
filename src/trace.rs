//! Optional instruction and register-port trace, enabled by the `trace`
//! feature, for hunting the first divergence from the reference.

use crate::cpu::Cpu;

/// Record the opcode about to execute.
pub(crate) fn opcode(cpu: &Cpu, position: (u64, u32, i32), opcode: u8) {
    #[cfg(feature = "trace")]
    {
        println!(
            "{abs:08x} {v:03}:{h:04x} {pb:02x}:{pc:04x} {opcode:02x} a={a:04x} x={x:04x} y={y:04x} sp={sp:04x} db={db:02x} dp={dp:04x} p={p:02x}{e}",
            abs = position.0,
            v = position.1,
            h = position.2,
            pb = cpu.pb,
            pc = cpu.pc.wrapping_sub(1),
            a = cpu.a,
            x = cpu.x,
            y = cpu.y,
            sp = cpu.sp,
            db = cpu.db,
            dp = cpu.dp,
            p = cpu.p,
            e = if cpu.e { "e" } else { "n" },
        );
    }
    #[cfg(not(feature = "trace"))]
    let _ = (cpu, position, opcode);
}

/// Record a CPU access to a hardware register.
pub(crate) fn register(cycles: u64, address: u32, value: u8, write: bool) {
    #[cfg(feature = "trace")]
    {
        let kind = if write { "w" } else { "r" };
        println!("{cycles:08x}   {kind} {address:06x}={value:02x}");
    }
    #[cfg(not(feature = "trace"))]
    let _ = (cycles, address, value, write);
}

/// Record a write to a byte of work RAM below `$0200`. Only compiled
/// with the `trace` feature, like the call sites that filter addresses.
#[cfg(feature = "trace")]
pub(crate) fn variable(cycles: u64, address: u32, value: u8) {
    println!("{cycles:08x}   w {address:06x}={value:02x}");
}

/// Record a main CPU access to an audio port with the SPC700 cycle it
/// landed on. Only compiled with the `trace` feature, like the call sites.
#[cfg(feature = "trace")]
pub(crate) fn port(write: bool, port: u8, value: u8, cycles: u64, spc: u64) {
    let kind = if write { "CW" } else { "CR" };
    println!("{kind} {port} {value:02x} {cycles:x} {spc}");
}

/// Record the start of an SPC700 instruction: the opcode address and the
/// registers before it executes, with the SPC700 cycle the fetch landed
/// on, with the registers `A, X, Y, SP, PSW` before it executes (trace
/// feature; `RETROFLUX_SPCI` with the cycle window
/// `RETROFLUX_SPCI_LO..=RETROFLUX_SPCI_HI`).
#[cfg(feature = "trace")]
pub(crate) fn spc_instruction(pc: u16, opcode: u8, regs: [u8; 5], spc: u64) {
    let [a, x, y, sp, psw] = regs;
    static WINDOW: std::sync::OnceLock<Option<(u64, u64)>> = std::sync::OnceLock::new();
    let Some((lo, hi)) = *WINDOW.get_or_init(|| {
        std::env::var_os("RETROFLUX_SPCI")?;
        let env = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or(0)
        };
        let lo = env("RETROFLUX_SPCI_LO");
        let hi = match std::env::var_os("RETROFLUX_SPCI_HI") {
            Some(text) => text.to_string_lossy().parse().unwrap_or(u64::MAX),
            None => u64::MAX,
        };
        Some((lo, hi))
    }) else {
        return;
    };
    if (lo..=hi).contains(&spc) {
        println!(
            "I {spc} {pc:04x} {opcode:02x} a={a:02x} x={x:02x} y={y:02x} sp={sp:02x} p={psw:02x}"
        );
    }
}

/// Whether palette writes are reported (`RETROFLUX_CGRAM`, trace
/// feature).
#[cfg(feature = "trace")]
pub(crate) fn cgram_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RETROFLUX_CGRAM").is_some())
}

/// Record a palette write's second byte (`$2122`): the scanline and
/// dot, whether the DMA engine is running, the palette index and its
/// new colour (trace feature; `RETROFLUX_CGRAM`).
#[cfg(feature = "trace")]
pub(crate) fn cgram(v: u32, cycles: i32, dma: bool, address: u16, color: u16) {
    println!(
        "CGRAM {v:03}:{cycles:04x} {} {address:04x}={color:04x}",
        i32::from(dma)
    );
}

/// Record a sprite memory write (`$2104`): the scanline and dot, the
/// DMA engine flag, the write phase (low or high byte), the sprite
/// memory address and the byte (trace feature; `RETROFLUX_OAM`).
#[cfg(feature = "trace")]
pub(crate) fn oam_write(v: u32, cycles: i32, dma: bool, flip: u8, address: u16, value: u8) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("RETROFLUX_OAM").is_some()) {
        return;
    }
    println!(
        "OAMW {v:03}:{cycles:04x} {} {} {address:03x} {value:02x}",
        i32::from(dma),
        flip & 1
    );
}

/// Record an SPC700 access to a DSP register with the SPC700 cycle it
/// landed on. Only compiled with the `trace` feature, like the call
/// sites; enabled by the `RETROFLUX_DSPIO` environment variable.
#[cfg(feature = "trace")]
pub(crate) fn dsp_io(write: bool, address: u8, value: u8, spc: u64) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("RETROFLUX_DSPIO").is_some()) {
        return;
    }
    println!(
        "D{kind} {spc} {address:02x} {value:02x}",
        kind = if write { 'W' } else { 'R' }
    );
}

/// Record an SPC700 write to its RAM with the SPC700 cycle it landed
/// on and the program counter after the instruction's operand fetches.
/// Only compiled with the `trace` feature, like the call sites; enabled
/// by the `RETROFLUX_SPCW` environment variable and limited to the SPC700
/// cycle range `RETROFLUX_SPCW_LO..=RETROFLUX_SPCW_HI`.
#[cfg(feature = "trace")]
pub(crate) fn spc_write(pc: u16, address: u16, value: u8, spc: u64) {
    static WINDOW: std::sync::OnceLock<Option<(u64, u64)>> = std::sync::OnceLock::new();
    let Some((lo, hi)) = *WINDOW.get_or_init(|| {
        std::env::var_os("RETROFLUX_SPCW")?;
        let env = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or(0)
        };
        let lo = env("RETROFLUX_SPCW_LO");
        let hi = match std::env::var_os("RETROFLUX_SPCW_HI") {
            Some(text) => text.to_string_lossy().parse().unwrap_or(u64::MAX),
            None => u64::MAX,
        };
        Some((lo, hi))
    }) else {
        return;
    };
    if (lo..=hi).contains(&spc) {
        println!("W {spc} {pc:04x} {address:04x} {value:02x}");
    }
}

/// Record an SPC700 read of a register in `$00F0-$00FF` with the SPC700
/// cycle it landed on (trace feature; same window as `spc_write`).
#[cfg(feature = "trace")]
pub(crate) fn spc_read(pc: u16, address: u16, value: u8, spc: u64) {
    static WINDOW: std::sync::OnceLock<Option<(u64, u64)>> = std::sync::OnceLock::new();
    let Some((lo, hi)) = *WINDOW.get_or_init(|| {
        std::env::var_os("RETROFLUX_SPCW")?;
        let env = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or(0)
        };
        let lo = env("RETROFLUX_SPCW_LO");
        let hi = match std::env::var_os("RETROFLUX_SPCW_HI") {
            Some(text) => text.to_string_lossy().parse().unwrap_or(u64::MAX),
            None => u64::MAX,
        };
        Some((lo, hi))
    }) else {
        return;
    };
    if (lo..=hi).contains(&spc) {
        println!("R {spc} {pc:04x} {address:04x} {value:02x}");
    }
}

/// Record a CPU or DMA write to a PPU register with the scanline and
/// cycle it landed on (trace feature; `RETROFLUX_PPUTRACE`).
#[cfg(feature = "trace")]
pub(crate) fn ppu_reg(v: u32, cycles: i32, reg: u16, value: u8) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("RETROFLUX_PPUTRACE").is_some()) {
        return;
    }
    println!("P {v:03} {cycles} {reg:04x} {value:02x}");
}

/// Record a screen update batch: the lines drawn in one flush (trace
/// feature; `RETROFLUX_UPD`).
#[cfg(feature = "trace")]
pub(crate) fn update_screen(start_y: usize, end_y: usize) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("RETROFLUX_UPD").is_some()) {
        return;
    }
    println!("UPD {start_y}..{end_y}");
}

/// Record a VRAM data port write with the word address it targeted,
/// whether or not blanking let it through (trace feature;
/// `RETROFLUX_VRAMTRACE`).
#[cfg(feature = "trace")]
pub(crate) fn vram_write(v: u32, cycles: i32, reg: u16, address: u16, value: u8) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("RETROFLUX_VRAMTRACE").is_some()) {
        return;
    }
    println!(
        "VW {v:03}:{cycles:04x} {reg:04x} {:04x}={value:02x}",
        address << 1 | (reg & 1)
    );
}

/// Record a byte stored into video RAM.
#[cfg(feature = "trace")]
pub(crate) fn vram(line: u32, address: u16, value: u8) {
    println!("VRAM {line:03} {address:04x}={value:02x}");
}

/// Record the start of a general-purpose DMA.
pub(crate) fn dma(cycles: u64, channel: usize, count: u32, source: u32, b_address: u8) {
    #[cfg(feature = "trace")]
    {
        println!(
            "{cycles:08x}   dma{channel} {count} bytes from {source:06x} to $21{b_address:02x}"
        );
    }
    #[cfg(not(feature = "trace"))]
    let _ = (cycles, channel, count, source, b_address);
}

/// Record a scheduler event.
pub(crate) fn event(cycles: u64, name: &str) {
    #[cfg(feature = "trace")]
    {
        println!("{cycles:08x}   event {name}");
    }
    #[cfg(not(feature = "trace"))]
    let _ = (cycles, name);
}
