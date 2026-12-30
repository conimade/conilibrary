//! Windows native platform bridges for the ConiReader desktop host.
//!
//! - [`win_fonts`]: on-demand `fontdb` scanning of `C:\Windows\Fonts` for
//!   system CJK fonts (no bundled font files).

pub mod win_fonts;
