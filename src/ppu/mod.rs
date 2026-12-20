//! Picture processing unit: registers, VRAM, OAM and CGRAM, plus the lazy
//! line renderer.
//!
//! Lines are rendered lazily: at the render event of each visible line the
//! scrolls and mode-7 matrix are captured, and the pixels are produced
//! later from the register state at that point. Register writes that change
//! how pixels look first flush the lines captured so far.

// Keep the cause out of uninstrumented builds, including the call sites.
macro_rules! flush {
    ($ppu:expr, $cause:ident) => {
        $ppu.flush_for(
            #[cfg(feature = "profile")]
            crate::profile::$cause,
        )
    };
}
pub(crate) use flush;

mod draw;
mod regs;
mod render;

#[cfg(test)]
mod tests;

/// Version byte of the 5C77 PPU reported by `$213E`.
pub(crate) const MODEL_5C77: u8 = 0x01;
/// Version byte of the 5C78 CPU reported by `$213F`.
pub(crate) const MODEL_5C78: u8 = 0x03;
/// Size of video RAM in bytes.
pub(crate) const VRAM_SIZE: usize = 0x1_0000;
/// Size of OAM including the high-bit table.
const OAM_SIZE: usize = 512 + 32;
/// Visible scanlines in the tallest display mode.
pub(crate) const MAX_LINES: usize = 239;

/// A completed VBlank presentation, independent of the raster now being drawn.
#[derive(Default)]
pub(crate) struct Picture {
    pub pixels: Vec<u16>,
    pub width: usize,
    pub height: u32,
}

/// Video RAM address register (`$2115-$2117`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Vma {
    pub address: u16,
    /// Write to the high byte first.
    pub high: bool,
    pub increment: u16,
    /// Bytes per tile for tiled increments, zero for linear.
    pub full_graphic_count: u16,
    pub mask1: u16,
    pub shift: u16,
}

/// Background layer scroll state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bg {
    pub sc_base: u16,
    pub sc_size: u8,
    pub name_base: u16,
    pub h_offset: u16,
    pub v_offset: u16,
    pub size: u8,
}

/// Per-line captured register state used when the line is finally drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LineData {
    pub bg: [Bg; 4],
    pub matrix: [i16; 4],
    pub centre: (i16, i16),
    pub m7_offset: (i16, i16),
}

/// Mode-7 transform state.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Mode7 {
    pub repeat: u8,
    pub vflip: bool,
    pub hflip: bool,
    pub matrix: [u16; 4],
    pub centre_x: u16,
    pub centre_y: u16,
    pub h_offset: u16,
    pub v_offset: u16,
    /// Last byte written to `$211B-$2120`.
    pub last_byte: u8,
    /// True once `$211B` or `$211C` has been written since the last
    /// multiplication read.
    pub need_multiply: bool,
}

/// Video processor state.
pub(crate) struct Ppu {
    pub vram: Box<[u8; VRAM_SIZE]>,
    pub oam: Box<[u8; OAM_SIZE]>,
    pub cgdata: Box<[u16; 256]>,
    pub vma: Vma,
    pub vram_read_buffer: u16,
    /// Work RAM address for `$2180` (18 bits).
    pub wram: u32,
    pub brightness: u8,
    pub max_brightness: u8,
    pub forced_blanking: bool,
    pub bg_mode: u8,
    pub bg3_priority: bool,
    pub bg: [Bg; 4],
    /// Last byte written to `$210D-$2114`.
    pub bgnx_ofs_byte: u8,
    pub mosaic: u8,
    pub mosaic_start: u32,
    pub bg_mosaic: [bool; 4],
    pub mode7: Mode7,
    pub cgadd: u8,
    pub cgflip: bool,
    pub cgflip_read: bool,
    pub cg_saved_byte: u8,
    /// Last value written to `$2134-$2136`.
    pub multiply_result: i32,
    /// Last values written to `$2102` and `$2103`.
    pub fill_oamadd: [u8; 2],
    pub oam_addr: u16,
    pub saved_oam_addr: u16,
    pub oam_flip: u8,
    pub oam_read_flip: u8,
    pub oam_priority_rotation: bool,
    pub oam_write_register: u16,
    pub first_sprite: u8,
    pub obj_name_base: u16,
    pub obj_name_select: u16,
    pub obj_size_select: u8,
    pub obj_changed: bool,
    /// Per target (BG1-4, OBJ, color window): window 1/2 enable and inside flags.
    pub clip_window1_enable: [bool; 6],
    pub clip_window2_enable: [bool; 6],
    pub clip_window1_inside: [bool; 6],
    pub clip_window2_inside: [bool; 6],
    pub clip_window_overlap_logic: [u8; 6],
    pub window1_left: u8,
    pub window1_right: u8,
    pub window2_left: u8,
    pub window2_right: u8,
    pub range_time_over: u8,
    pub hv_latched: bool,
    pub h_beam_latched: u16,
    pub v_beam_latched: u16,
    pub h_beam_flip: bool,
    pub v_beam_flip: bool,
    /// Latch for reads of `$2100-$213E`.
    pub open_bus1: u8,
    /// Latch for reads of `$213B-$213F`.
    pub open_bus2: u8,
    pub interlace: bool,
    pub pseudo_hires: bool,
    pub interlace_obj: bool,
    /// `$212C`: main screen layers.
    pub tm: u8,
    /// `$212D`: sub screen layers.
    pub ts: u8,
    /// `$212E`: main screen window layers.
    pub tmw: u8,
    /// `$212F`: sub screen window layers.
    pub tsw: u8,
    /// `$2130`: color math control.
    pub cgwsel: u8,
    /// `$2131`: color math addition/subtraction.
    pub cgadsub: u8,
    /// `$2132`: fixed colour red, green and blue components.
    pub fixed_colour: [u8; 3],
    /// `$2133`: mode select.
    pub setini: u8,
    /// True when the window masks must be rebuilt before the next draw.
    pub recompute_clip_windows: bool,
    /// Lines captured but not yet drawn.
    pub previous_line: u8,
    pub current_line: u8,
    pub line_data: [LineData; MAX_LINES],
    /// Drawn frame in RGB565, 256 pixels per line.
    pub screen: Box<[u16; 256 * MAX_LINES]>,
    /// Reuse the storage for as many VBlanks as a single CPU step crosses.
    pictures: Vec<Picture>,
    completed: usize,
    /// True when the PAL video system is selected.
    pub pal: bool,
    /// True when VRAM writes outside blanking are blocked.
    pub block_invalid_vram: bool,
    /// Current interlace field (`$213F` bit 7).
    pub interlace_field: bool,
    /// Line composition state.
    pub render: render::Renderer,
}

crate::state::record!(Vma {
    address,
    high,
    increment,
    full_graphic_count,
    mask1,
    shift,
});

crate::state::record!(Bg {
    sc_base,
    sc_size,
    name_base,
    h_offset,
    v_offset,
    size,
});

crate::state::record!(LineData {
    bg,
    matrix,
    centre,
    m7_offset,
});

crate::state::record!(Mode7 {
    repeat,
    vflip,
    hflip,
    matrix,
    centre_x,
    centre_y,
    h_offset,
    v_offset,
    last_byte,
    need_multiply,
});

// Pictures are already delivered and begin_step resets the count. The
// immutable region and VRAM policy come from the cartridge and this core.
crate::state::record!(Ppu {
    vram, oam, cgdata, vma, vram_read_buffer, wram, brightness, max_brightness,
    forced_blanking, bg_mode, bg3_priority, bg, bgnx_ofs_byte, mosaic, mosaic_start,
    bg_mosaic, mode7, cgadd, cgflip, cgflip_read, cg_saved_byte, multiply_result,
    fill_oamadd, oam_addr, saved_oam_addr, oam_flip, oam_read_flip, oam_priority_rotation,
    oam_write_register, first_sprite, obj_name_base, obj_name_select, obj_size_select,
    obj_changed, clip_window1_enable, clip_window2_enable, clip_window1_inside,
    clip_window2_inside, clip_window_overlap_logic, window1_left, window1_right,
    window2_left, window2_right, range_time_over, hv_latched, h_beam_latched,
    v_beam_latched, h_beam_flip, v_beam_flip, open_bus1, open_bus2, interlace,
    pseudo_hires, interlace_obj, tm, ts, tmw, tsw, cgwsel, cgadsub, fixed_colour, setini,
    recompute_clip_windows, previous_line, current_line, line_data, screen,
    interlace_field, render,
} skip {
    pictures, completed, pal, block_invalid_vram,
});

impl Vma {
    fn valid(&self) -> bool {
        // Switching back to linear mode leaves mask1 and shift latched.
        matches!(self.increment, 1 | 32 | 128)
            && matches!(
                (self.full_graphic_count, self.mask1, self.shift),
                (0, 0, 0) | (0 | 32, 255, 5) | (0 | 64, 511, 6) | (0 | 128, 1023, 7)
            )
    }
}

impl Bg {
    fn valid(&self) -> bool {
        self.sc_base & !0x7c00 == 0
            && self.sc_size < 4
            && self.name_base & !0x7000 == 0
            && self.size < 2
    }
}

impl Ppu {
    pub(crate) fn valid(&self) -> bool {
        self.vma.valid()
            && self.wram <= 0x1ffff
            && self.brightness <= 15
            && self.max_brightness <= 15
            && self.bg_mode <= 7
            && self.bg.iter().all(Bg::valid)
            && self.mosaic <= 16
            && self.mosaic_start <= MAX_LINES as u32
            && matches!(self.mode7.repeat, 0 | 2 | 3)
            && self.oam_addr <= 0x1ff
            && self.saved_oam_addr <= 0x1ff
            && self.oam_flip <= 1
            && self.oam_read_flip <= 1
            && self.first_sprite < 128
            && self.obj_size_select <= 7
            && self.obj_name_base & !0xc000 == 0
            && self.obj_name_select & !0x6000 == 0
            && self
                .clip_window_overlap_logic
                .iter()
                .all(|&logic| logic < 4)
            && self.fixed_colour.iter().all(|&c| c < 32)
            && self.cgdata.iter().all(|&c| c <= 0x7fff)
            && self.previous_line <= self.current_line
            && usize::from(self.current_line) <= MAX_LINES
            && self
                .line_data
                .iter()
                .all(|line| line.bg.iter().all(Bg::valid))
    }

    /// Power-on state.
    pub(crate) fn new(pal: bool) -> Self {
        let mut ppu = Self {
            vram: crate::util::boxed_array(0),
            oam: crate::util::boxed_array(0),
            cgdata: crate::util::boxed_words(0),
            vma: Vma {
                address: 0,
                high: false,
                increment: 1,
                full_graphic_count: 0,
                mask1: 0,
                shift: 0,
            },
            vram_read_buffer: 0,
            wram: 0,
            brightness: 0,
            max_brightness: 0,
            forced_blanking: true,
            bg_mode: 0,
            bg3_priority: false,
            bg: [Bg::default(); 4],
            bgnx_ofs_byte: 0,
            mosaic: 0,
            mosaic_start: 0,
            bg_mosaic: [false; 4],
            mode7: Mode7::default(),
            cgadd: 0,
            cgflip: false,
            cgflip_read: false,
            cg_saved_byte: 0,
            multiply_result: 0,
            fill_oamadd: [0; 2],
            oam_addr: 0,
            saved_oam_addr: 0,
            oam_flip: 0,
            oam_read_flip: 0,
            oam_priority_rotation: false,
            oam_write_register: 0,
            first_sprite: 0,
            obj_name_base: 0,
            obj_name_select: 0,
            obj_size_select: 0,
            obj_changed: true,
            clip_window1_enable: [false; 6],
            clip_window2_enable: [false; 6],
            clip_window1_inside: [true; 6],
            clip_window2_inside: [true; 6],
            clip_window_overlap_logic: [0; 6],
            window1_left: 1,
            window1_right: 0,
            window2_left: 1,
            window2_right: 0,
            range_time_over: 0,
            hv_latched: false,
            h_beam_latched: 0,
            v_beam_latched: 0,
            h_beam_flip: false,
            v_beam_flip: false,
            open_bus1: 0,
            open_bus2: 0,
            interlace: false,
            pseudo_hires: false,
            interlace_obj: false,
            tm: 0,
            ts: 0,
            tmw: 0,
            tsw: 0,
            cgwsel: 0,
            cgadsub: 0,
            fixed_colour: [0; 3],
            setini: 0,
            recompute_clip_windows: true,
            previous_line: 0,
            current_line: 0,
            line_data: [LineData {
                bg: [Bg::default(); 4],
                matrix: [0; 4],
                centre: (0, 0),
                m7_offset: (0, 0),
            }; MAX_LINES],
            screen: crate::util::boxed_words(0),
            pictures: Vec::new(),
            completed: 0,
            pal,
            block_invalid_vram: true,
            interlace_field: false,
            render: render::Renderer::new(),
        };
        for c in 0..256 {
            let red = ((c & 7) << 2) as u16;
            let green = (((c >> 3) & 7) << 2) as u16;
            let blue = if c & 0x80 != 0 { 16 } else { 0 };
            ppu.cgdata[c] = red | green << 5 | blue << 10;
        }
        ppu
    }

    /// Draw the lines captured since the last flush.
    pub(crate) fn flush(&mut self) {
        flush!(self, FlushCauseOther);
    }

    pub(crate) fn flush_for(&mut self, #[cfg(feature = "profile")] cause: crate::profile::Counter) {
        if self.previous_line != self.current_line {
            self.render_pending_for(
                #[cfg(feature = "profile")]
                cause,
            );
        }
    }

    /// Print the object memory and object registers at the first visible
    /// line of the frames in the `RETROFLUX_OAM_FRAMES` window (traces).
    #[cfg(feature = "trace")]
    fn trace_oam(&self) {
        static FRAME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        static WINDOW: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
        let window = *WINDOW.get_or_init(|| {
            let env = |name: &str| {
                std::env::var(name)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(usize::MAX)
            };
            (
                env("RETROFLUX_OAM_FRAMES_LO"),
                env("RETROFLUX_OAM_FRAMES_HI"),
            )
        });
        let frame = FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !(window.0..=window.1).contains(&frame) {
            return;
        }
        println!(
            "OAMF {frame} base={:x} sel={:x} size={:x} first={} rot={} oamaddr={:x} flip={} tm={:02x} ts={:02x} flg={:02x} ini={:02x}",
            self.obj_name_base,
            self.obj_name_select,
            self.obj_size_select,
            self.first_sprite,
            u8::from(self.oam_priority_rotation),
            self.oam_addr,
            self.oam_flip,
            self.tm,
            self.ts,
            self.brightness | u8::from(self.forced_blanking) << 7,
            self.setini
        );
        for (i, chunk) in self.oam.chunks(32).enumerate() {
            let bytes: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
            println!("OAMD {:03x} {}", i * 32, bytes.join(" "));
        }
    }

    /// Capture the registers that apply to visible line `line`.
    pub(crate) fn render_line(&mut self, line: u8) {
        #[cfg(feature = "trace")]
        if line == 0 {
            self.trace_oam();
        }
        let mut data = LineData {
            bg: self.bg,
            matrix: [0; 4],
            centre: (0, 0),
            m7_offset: (0, 0),
        };
        for bg in &mut data.bg {
            bg.v_offset = bg.v_offset.wrapping_add(1);
        }
        if self.bg_mode == 7 {
            let m7 = &self.mode7;
            data.matrix = m7.matrix.map(|v| v as i16);
            data.centre = (m7.centre_x as i16, m7.centre_y as i16);
            data.m7_offset = (m7.h_offset as i16, m7.v_offset as i16);
        }
        self.line_data[usize::from(line)] = data;
        self.current_line = line + 1;
    }

    /// A host step ends at an instruction boundary, not necessarily at VBlank.
    pub(crate) fn begin_step(&mut self) {
        self.completed = 0;
    }

    /// Pictures in the order in which the raster completed them this step.
    pub(crate) fn pictures(&self) -> &[Picture] {
        &self.pictures[..self.completed]
    }

    /// Preserve the completed raster before a long DMA can overwrite it.
    pub(crate) fn end_frame(&mut self, height: u32) {
        flush!(self, FlushCauseFrame);
        if self.completed == self.pictures.len() {
            self.pictures.push(Picture::default());
        }
        self.render
            .capture(&self.screen[..], height, &mut self.pictures[self.completed]);
        self.completed += 1;
    }
}
