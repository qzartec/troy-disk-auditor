use std::io::{self, Cursor, Write};
use std::path::PathBuf;

use troy_platform::{AtomicCommitOptions, AtomicFileTransaction};

fn main() -> io::Result<()> {
    let icon = image::load_from_memory(include_bytes!("../assets/troy-app.png"))
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Cursor::new(Vec::new());
    for size in sizes {
        let start = images.position() as u32;
        icon.resize_exact(size, size, image::imageops::FilterType::Lanczos3)
            .write_to(&mut images, image::ImageFormat::Png)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let dim = if size >= 256 { 0u8 } else { size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(images.position() as u32 - start).to_le_bytes());
        out.extend_from_slice(&(6 + 16 * sizes.len() as u32 + start).to_le_bytes());
    }
    out.write_all(images.get_ref())?;
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("troy-app.ico");
    let mut tx = AtomicFileTransaction::create(&target)?;
    tx.write_all(&out)?;
    let _ = tx.commit(AtomicCommitOptions::default())?;
    Ok(())
}
