//! Keep a nominal 256-dot viewport while reserving room for hires and overscan.
//! Only base height changes require a frontend callback during play.
use retroflux_libretro_export::{VideoGeometry, export_core};

export_core!(
    native_core::ExportCore,
    Rgb565,
    geometry = VideoGeometry::bounded(512, 239).with_base_width(256),
);

#[cfg(test)]
#[allow(unsafe_code, reason = "exercise the exported C ABI")]
mod tests;
