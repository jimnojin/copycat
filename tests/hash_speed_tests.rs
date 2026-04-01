use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

use anyhow::{Context, Result};
use imohash::Hasher as ImoHasher;
use tempfile::tempdir;

#[test]
fn hashes_generated_file_consistently() -> Result<()> {
    let temp_dir = tempdir()?;
    let file_path = temp_dir.path().join("fixture.bin");

    write_deterministic_file(&file_path, 32 * 1024, 0xDEADBEEFCAFEBABE)?;
    let contents = std::fs::read(&file_path).context("Failed to read generated fixture")?;

    assert_eq!(contents.len(), 32 * 1024);

    let hasher = ImoHasher::new();
    let first = hasher
        .sum(&contents)
        .context("Failed to hash generated fixture")?;
    let second = hasher
        .sum(&contents)
        .context("Failed to hash generated fixture a second time")?;

    assert_eq!(first, second);

    Ok(())
}

fn write_deterministic_file(path: &Path, size: usize, seed: u64) -> Result<()> {
    let file = File::create(path)
        .with_context(|| format!("Failed to create benchmark fixture {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut generator = XorShift64::new(seed);
    let mut buffer = [0_u8; 64 * 1024];
    let mut remaining = size;

    while remaining > 0 {
        let chunk_len = remaining.min(buffer.len());
        generator.fill_bytes(&mut buffer[..chunk_len]);
        writer
            .write_all(&buffer[..chunk_len])
            .with_context(|| format!("Failed to write benchmark fixture {}", path.display()))?;
        remaining -= chunk_len;
    }

    writer
        .flush()
        .with_context(|| format!("Failed to flush benchmark fixture {}", path.display()))?;

    Ok(())
}

struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    fn new(seed: u64) -> Self {
        let state = if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        };

        Self { state }
    }

    fn next_u64(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.state = value;
        value
    }

    fn fill_bytes(&mut self, output: &mut [u8]) {
        for chunk in output.chunks_mut(std::mem::size_of::<u64>()) {
            let random = self.next_u64().to_le_bytes();
            let len = chunk.len();
            chunk.copy_from_slice(&random[..len]);
        }
    }
}
