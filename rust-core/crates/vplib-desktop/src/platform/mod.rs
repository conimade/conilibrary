//! Windows native platform bridges for the ConiLibrary desktop host.
//!
//! - [`win_pdf`]: WinRT `Windows.Data.Pdf` background rasterization into
//!   RGBA8 buffers and `wgpu::Texture` uploads.
//! - [`win_fonts`]: on-demand `fontdb` scanning of `C:\Windows\Fonts` for
//!   system CJK fonts (no bundled font files).

pub mod win_background;
pub mod win_fonts;
pub mod win_pdf;
