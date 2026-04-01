use std::{
    fs::File,
    hint::black_box,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use imohash::Hasher as ImoHasher;
use tempfile::{TempDir, tempdir};

fn hash_speed_benchmarks(criterion: &mut Criterion) {
    let fixtures = BenchmarkFixtures::new(FILE_SIZES).expect("failed to create benchmark fixtures");
    benchmark_hash_only(criterion, &fixtures);
    benchmark_read_and_hash(criterion, &fixtures);
}

fn benchmark_hash_only(criterion: &mut Criterion, fixtures: &BenchmarkFixtures) {
    let mut group = criterion.benchmark_group("hash_only");
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    group.sample_size(10);

    for fixture in fixtures.iter() {
        group.throughput(Throughput::Bytes(fixture.size as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(human_size(fixture.size)),
            fixture,
            |bench, fixture| {
                let hasher = ImoHasher::new();
                let contents = fixture.contents.as_slice();

                bench.iter(|| {
                    black_box(
                        hasher
                            .sum(black_box(contents))
                            .expect("failed to hash in-memory fixture"),
                    )
                });
            },
        );
    }

    group.finish();
}

fn benchmark_read_and_hash(criterion: &mut Criterion, fixtures: &BenchmarkFixtures) {
    let mut group = criterion.benchmark_group("read_and_hash");
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    group.sample_size(10);

    for fixture in fixtures.iter() {
        group.throughput(Throughput::Bytes(fixture.size as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(human_size(fixture.size)),
            fixture,
            |bench, fixture| {
                let hasher = ImoHasher::new();

                bench.iter(|| {
                    let contents = std::fs::read(&fixture.path)
                        .expect("failed to read benchmark fixture from disk");
                    black_box(
                        hasher
                            .sum(black_box(&contents))
                            .expect("failed to hash fixture read from disk"),
                    )
                });
            },
        );
    }

    group.finish();
}

struct BenchmarkFixtures {
    _temp_dir: TempDir,
    fixtures: Vec<BenchmarkFixture>,
}

impl BenchmarkFixtures {
    fn new(file_sizes: &[usize]) -> Result<Self> {
        let temp_dir = tempdir().context("failed to create benchmark temp dir")?;
        let mut fixtures = Vec::with_capacity(file_sizes.len());

        for (index, size) in file_sizes.iter().copied().enumerate() {
            let path = temp_dir.path().join(format!("fixture_{size}.bin"));
            write_deterministic_file(&path, size, 0xA5A5_A5A5_A5A5_A5A5 ^ index as u64)?;
            let contents = std::fs::read(&path)
                .with_context(|| format!("failed to read benchmark fixture {}", path.display()))?;

            fixtures.push(BenchmarkFixture {
                path,
                size,
                contents,
            });
        }

        Ok(Self {
            _temp_dir: temp_dir,
            fixtures,
        })
    }

    fn iter(&self) -> impl Iterator<Item = &BenchmarkFixture> {
        self.fixtures.iter()
    }
}

struct BenchmarkFixture {
    path: PathBuf,
    size: usize,
    contents: Vec<u8>,
}

const FILE_SIZES: &[usize] = &[
    4 * 1024,
    64 * 1024,
    1 * 1024 * 1024,
    16 * 1024 * 1024,
    64 * 1024 * 1024,
];

fn write_deterministic_file(path: &Path, size: usize, seed: u64) -> Result<()> {
    let file = File::create(path)
        .with_context(|| format!("failed to create benchmark fixture {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut generator = XorShift64::new(seed);
    let mut buffer = [0_u8; 64 * 1024];
    let mut remaining = size;

    while remaining > 0 {
        let chunk_len = remaining.min(buffer.len());
        generator.fill_bytes(&mut buffer[..chunk_len]);
        writer
            .write_all(&buffer[..chunk_len])
            .with_context(|| format!("failed to write benchmark fixture {}", path.display()))?;
        remaining -= chunk_len;
    }

    writer
        .flush()
        .with_context(|| format!("failed to flush benchmark fixture {}", path.display()))?;

    Ok(())
}

fn human_size(bytes: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = 1024 * 1024;
    const GIB: usize = 1024 * 1024 * 1024;

    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.0} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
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

criterion_group!(benches, hash_speed_benchmarks);
criterion_main!(benches);
