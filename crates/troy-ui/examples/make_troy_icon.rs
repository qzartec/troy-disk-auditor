//! Rebuild the multi-resolution Windows icon from the application icon artwork.
use std::io::{Cursor, Write};
fn main() -> std::io::Result<()> {
    let icon = image::load_from_memory(include_bytes!("../assets/troy-app.png")).unwrap();
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Cursor::new(Vec::new());
    for size in sizes {
        let start = images.position() as u32;
        icon.resize_exact(size, size, image::imageops::FilterType::Lanczos3)
            .write_to(&mut images, image::ImageFormat::Png)
            .unwrap();
        out.extend_from_slice(&[size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(images.position() as u32 - start).to_le_bytes());
        out.extend_from_slice(&(6 + 16 * sizes.len() as u32 + start).to_le_bytes());
    }
    out.write_all(images.get_ref())?;
    std::fs::write(
        concat!(env!("CARGO_MANIFEST_DIR"), "/assets/troy-app.ico"),
        out,
    )
}
