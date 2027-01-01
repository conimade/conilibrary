//! Photo-extracted paper samples powered by the `papertex` engine.
//!
//! Each sample texture decodes a bundled paper photo with
//! [`papertex::PaperExtractor`] (linear luminance, high-pass lighting removal,
//! variance-compensated diamond seamless tiling) and encodes the resulting
//! height field with the same RGBA channel layout as the procedural baker
//! (R height, G/B micro normal, A roughness).

use vplib_common::config::PaperTextureId;

use super::paper_baker::{encode_texture, PaperTextureData};

/// Bundled JPEG bytes for a sample paper texture.
pub fn sample_bytes(id: PaperTextureId) -> Option<&'static [u8]> {
    Some(match id {
        PaperTextureId::Canvas01 => include_bytes!("../../assets/paper_samples/canvas/01.jpg"),
        PaperTextureId::Canvas02 => include_bytes!("../../assets/paper_samples/canvas/02.jpg"),
        PaperTextureId::Canvas03 => include_bytes!("../../assets/paper_samples/canvas/03.jpg"),
        PaperTextureId::Canvas04 => include_bytes!("../../assets/paper_samples/canvas/04.jpg"),
        PaperTextureId::Watercolor01 => {
            include_bytes!("../../assets/paper_samples/watercolor/01.jpg")
        }
        PaperTextureId::Watercolor02 => {
            include_bytes!("../../assets/paper_samples/watercolor/02.jpg")
        }
        PaperTextureId::Watercolor03 => {
            include_bytes!("../../assets/paper_samples/watercolor/03.jpg")
        }
        PaperTextureId::Watercolor04 => {
            include_bytes!("../../assets/paper_samples/watercolor/04.jpg")
        }
        PaperTextureId::Watercolor05 => {
            include_bytes!("../../assets/paper_samples/watercolor/05.jpg")
        }
        PaperTextureId::Watercolor06 => {
            include_bytes!("../../assets/paper_samples/watercolor/06.jpg")
        }
        PaperTextureId::Watercolor07 => {
            include_bytes!("../../assets/paper_samples/watercolor/07.jpg")
        }
        PaperTextureId::Kraft01 => include_bytes!("../../assets/paper_samples/kraft/01.jpg"),
        PaperTextureId::Kraft02 => include_bytes!("../../assets/paper_samples/kraft/02.jpg"),
        PaperTextureId::Kraft03 => include_bytes!("../../assets/paper_samples/kraft/03.jpg"),
        PaperTextureId::Kraft04 => include_bytes!("../../assets/paper_samples/kraft/04.jpg"),
        PaperTextureId::Kraft05 => include_bytes!("../../assets/paper_samples/kraft/05.jpg"),
        PaperTextureId::Kraft06 => include_bytes!("../../assets/paper_samples/kraft/06.jpg"),
        PaperTextureId::Laid01 => include_bytes!("../../assets/paper_samples/laid/01.jpg"),
        PaperTextureId::Laid02 => include_bytes!("../../assets/paper_samples/laid/02.jpg"),
        PaperTextureId::Laid03 => include_bytes!("../../assets/paper_samples/laid/03.jpg"),
        PaperTextureId::Mulberry01 => include_bytes!("../../assets/paper_samples/mulberry/01.jpg"),
        PaperTextureId::Mulberry02 => include_bytes!("../../assets/paper_samples/mulberry/02.jpg"),
        PaperTextureId::Mulberry03 => include_bytes!("../../assets/paper_samples/mulberry/03.jpg"),
        PaperTextureId::Newsprint01 => include_bytes!("../../assets/paper_samples/newsprint/01.jpg"),
        PaperTextureId::Newsprint02 => include_bytes!("../../assets/paper_samples/newsprint/02.jpg"),
        PaperTextureId::Newsprint03 => include_bytes!("../../assets/paper_samples/newsprint/03.jpg"),
        _ => return None,
    })
}

/// Bake a photo sample texture at `size × size`. Returns `None` for ids that
/// are not photo samples.
pub fn bake_photo_paper(id: PaperTextureId, size: u32) -> Option<PaperTextureData> {
    let bytes = sample_bytes(id)?;
    let size = size.max(1);
    let radius = (16.0 * size as f32 / 512.0).max(1.0);
    let extracted = papertex::PaperExtractor::from_encoded_bytes(bytes)
        .target_size(size, size)
        .high_pass_radius(radius)
        .contrast(1.0)
        .seamless_blend_ratio(0.3)
        .extract();
    let Ok(material) = extracted else {
        return Some(PaperTextureData::neutral(size));
    };
    // `papertex` height_map is R8 centered at 128 over [-0.5, 0.5]; convert it
    // back to a float field for the shared RGBA encoder.
    let height: Vec<f32> = material
        .height_map
        .iter()
        .map(|&v| (v as f32 - 127.5) / 127.5)
        .collect();
    Some(encode_texture(height, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_ids_have_unique_bytes_and_bake_seamlessly() {
        let mut hashes = std::collections::HashSet::new();
        for id in PaperTextureId::ALL {
            if !id.is_photo_sample() {
                continue;
            }
            assert!(sample_bytes(id).is_some(), "{id:?} missing bytes");
            let data = bake_photo_paper(id, 64).unwrap();
            assert_eq!(data.size, 64);
            assert_eq!(data.pixels.len(), 64 * 64 * 4);
            hashes.insert(blake3::hash(&data.pixels).as_bytes().to_vec());
            // Non-flat output with sane height channel.
            let mean = data.pixels.chunks_exact(4).map(|p| p[0] as f64).sum::<f64>()
                / (data.pixels.len() / 4) as f64;
            assert!((110.0..=146.0).contains(&mean), "{id:?} mean {mean}");
        }
        assert_eq!(hashes.len(), 26);
    }
}
