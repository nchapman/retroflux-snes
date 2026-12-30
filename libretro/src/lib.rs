//! Keep a nominal 256-dot viewport while reserving room for hires and overscan.
//! Only base height changes require a frontend callback during play.
use retroflux_libretro_export::export_core;

export_core!(native_core::Core, geometry = native_core::EXPORT_GEOMETRY);

#[cfg(test)]
#[allow(unsafe_code, reason = "exercise the exported C ABI")]
mod tests;
