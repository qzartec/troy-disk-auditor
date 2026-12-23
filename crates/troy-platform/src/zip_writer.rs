//! Pure-Rust streaming ZIP64 writer supporting Store and parallel SIMD Deflate (levels 0..9).
//!
//! Used both for asynchronous ZIP backups and for generating `.xlsx`
//! OpenXML spreadsheets without external zip crate dependencies.

use std::collections::BTreeMap;
use std::io::{self, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crc32fast::Hasher as Crc32Hasher;
use crossbeam_channel::bounded;
use flate2::{Compress, Compression, FlushCompress, Status};
use serde::{Deserialize, Serialize};

/// Chunk size (512 KiB) used for streaming reads, parallel Deflate blocks, and UI progress updates.
const STREAM_CHUNK_SIZE: usize = 512 * 1024;

/// Sample prefix (32 KiB) probed periodically when a large file enters incompressible fast-skip mode.
const INCOMPRESSIBLE_PROBE_BYTES: usize = 32 * 1024;

/// Final 2-byte RFC 1951 empty fixed-Huffman block (`BFINAL = 1, BTYPE = 01`, EOB symbol 256).
const EMPTY_FINAL_DEFLATE_BLOCK: [u8; 2] = [0x03, 0x00];

/// ZIP compression mode offered to the user in the Backup dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ZipCompressionLevel {
    /// No compression (Store, level 0) — fastest, 1:1 size.
    None,
    /// Weak / fast compression (Deflate level 1).
    Weak,
    /// Medium / balanced compression (Deflate level 5).
    #[default]
    Medium,
    /// Strong compression (Deflate level 7).
    Strong,
    /// Maximum compression (Deflate level 9) — smallest archive, slower.
    Maximum,
}

impl ZipCompressionLevel {
    /// Human-readable label for UI selection.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "No compression (Store)",
            Self::Weak => "Weak (Fast)",
            Self::Medium => "Medium (Balanced)",
            Self::Strong => "Strong (High)",
            Self::Maximum => "Maximum (Best)",
        }
    }

    /// All compression levels in order from fastest to smallest.
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Weak,
        Self::Medium,
        Self::Strong,
        Self::Maximum,
    ];

    /// Corresponding ZIP compression method (`0` = Store, `8` = Deflate).
    #[must_use]
    pub const fn zip_method(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Weak | Self::Medium | Self::Strong | Self::Maximum => 8,
        }
    }

    /// Corresponding `flate2::Compression` level.
    #[must_use]
    pub const fn flate2_level(self) -> Compression {
        match self {
            Self::None => Compression::none(),
            Self::Weak => Compression::new(1),
            Self::Medium => Compression::new(5),
            Self::Strong => Compression::new(7),
            Self::Maximum => Compression::new(9),
        }
    }
}

struct CentralDirRecord {
    name: Vec<u8>,
    method: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    dos_time: u16,
    dos_date: u16,
}

/// Reads up to `buf.len()` bytes from `reader`, looping only until `buf` is full or EOF (`0`) is reached.
fn read_full_chunk<R: io::Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Emits `input` as byte-aligned non-final RFC 1951 Stored (`BTYPE = 00, BFINAL = 0`) blocks.
///
/// Each 65,535-byte segment carries a 5-byte header (`0x00, LEN_LE, NLEN_LE`), running at raw
/// memory-copy bandwidth when a large stream consists of already-compressed data.
fn emit_nonfinal_stored_blocks(input: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let segs = (input.len() / 0xFFFF) + 1;
    out.reserve(input.len() + segs * 5);
    let mut offset = 0;
    while offset < input.len() {
        let take = (input.len() - offset).min(0xFFFF);
        let len16 = take as u16;
        let nlen16 = !len16;
        out.push(0x00); // BFINAL = 0, BTYPE = 00
        out.extend_from_slice(&len16.to_le_bytes());
        out.extend_from_slice(&nlen16.to_le_bytes());
        out.extend_from_slice(&input[offset..offset + take]);
        offset += take;
    }
}

/// Compresses `input` into `out` using a raw Deflate state (`zlib_header = false`), ending with
/// either `FlushCompress::Finish` (`BFINAL = 1`) or `FlushCompress::Sync` (`BFINAL = 0`, byte-aligned).
fn compress_raw_block(
    comp: &mut Compress,
    input: &[u8],
    out: &mut Vec<u8>,
    finish: bool,
) -> io::Result<()> {
    comp.reset();
    out.clear();
    out.reserve(input.len() + (input.len() >> 9) + 128);
    let flush = if finish {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };
    let mut pos = 0usize;
    loop {
        if out.len() == out.capacity() {
            out.reserve(16 * 1024);
        }
        let in_before = comp.total_in();
        let status = comp
            .compress_vec(&input[pos..], out, flush)
            .map_err(|e| io::Error::other(e.to_string()))?;
        pos += (comp.total_in() - in_before) as usize;
        if finish {
            if status == Status::StreamEnd {
                break;
            }
        } else if pos >= input.len() && out.len() < out.capacity() {
            break;
        }
    }
    Ok(())
}

/// Returns the number of parallel Deflate worker threads to use for multi-megabyte files,
/// leaving headroom for UI rendering and OS I/O scheduling.
fn parallel_deflate_workers() -> usize {
    let avail = thread::available_parallelism().map_or(4, usize::from);
    avail.saturating_sub(2).clamp(2, 8)
}

/// Streaming ZIP64 writer that requires **only `Write` (no `Seek`)**, using standard
/// ZIP64 Data Descriptors (general purpose bit 3, signature `0x08074b50`, 64-bit sizes).
///
/// Designed for writing valid `.zip` archives directly into non-seeking network streams
/// (S3 Multipart Upload, SFTP, FTP `STOR`, SSH `exec`) with zero local temporary files,
/// while supporting Store, inline Deflate, parallel SIMD Deflate, and incompressible fast-skip.
pub struct StreamingZipWriter<W: Write> {
    writer: W,
    entries: Vec<CentralDirRecord>,
    pos: u64,
    read_buf: Vec<u8>,
    comp_buf: Vec<u8>,
    header_buf: Vec<u8>,
    inline_comp: Option<(ZipCompressionLevel, Compress)>,
    always_zip64_dd: bool,
    finished: bool,
}

impl<W: Write> StreamingZipWriter<W> {
    /// Creates a new non-seeking ZIP64 writer emitting standard 64-bit ZIP64 Data Descriptors.
    pub fn new(writer: W) -> Self {
        Self::with_zip64_descriptors(writer, true)
    }

    /// Creates a streaming ZIP writer configuring whether Data Descriptors always use 64-bit
    /// sizes (`true`, standard for non-seeking ZIP64 streams) or promote dynamically at 4 GiB (`false`).
    pub fn with_zip64_descriptors(writer: W, always_zip64_dd: bool) -> Self {
        Self {
            writer,
            entries: Vec::new(),
            pos: 0,
            read_buf: vec![0u8; STREAM_CHUNK_SIZE],
            comp_buf: Vec::with_capacity(STREAM_CHUNK_SIZE + 1024),
            header_buf: Vec::with_capacity(512),
            inline_comp: None,
            always_zip64_dd,
            finished: false,
        }
    }

    fn write_tracked(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write_all(bytes)?;
        self.pos = self.pos.saturating_add(bytes.len() as u64);
        Ok(())
    }

    /// Writes an empty directory entry (trailing `/`) into the archive.
    pub fn write_directory(&mut self, archive_path: &str) -> io::Result<()> {
        let mut normalized = archive_path.replace('\\', "/");
        normalized = normalized.trim_start_matches('/').to_string();
        if !normalized.ends_with('/') {
            normalized.push('/');
        }
        let mut empty = io::Cursor::new(&[][..]);
        self.write_stream(&normalized, &mut empty, ZipCompressionLevel::None, |_| Ok(()))?;
        Ok(())
    }

    /// Writes a small in-memory slice as a ZIP entry.
    pub fn write_bytes(
        &mut self,
        archive_path: &str,
        data: &[u8],
        level: ZipCompressionLevel,
    ) -> io::Result<()> {
        let mut cursor = io::Cursor::new(data);
        self.write_stream(archive_path, &mut cursor, level, |_| Ok(()))?;
        Ok(())
    }

    /// Streams an entry from `reader` in chunks, invoking `on_chunk(bytes_processed)` as each
    /// chunk is committed to the output stream so callers get smooth live progress and instant
    /// pause/cancel responsiveness even on multi-gigabyte files.
    pub fn write_stream<R, F>(
        &mut self,
        archive_path: &str,
        reader: &mut R,
        level: ZipCompressionLevel,
        mut on_chunk: F,
    ) -> io::Result<u64>
    where
        R: io::Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        let normalized = archive_path.replace('\\', "/");
        let normalized = normalized.trim_start_matches('/');
        let name_bytes = normalized.as_bytes().to_vec();
        let method = level.zip_method();
        let local_header_offset = self.pos;

        // General purpose bit flag: bit 3 (data descriptor) | bit 11 (UTF-8 filename).
        let gp_flags: u16 = (1 << 3) | (1 << 11);
        let dos_time: u16 = 0;
        let dos_date: u16 = 0x5421; // 2022-01-01 default valid DOS date

        // When emitting 64-bit ZIP64 Data Descriptors (APPNOTE 4.3.9.2 / 4.5.3), attach a
        // 20-byte ZIP64 extra field (header 0x0001, data len 16, zeroed 64-bit sizes) in the
        // Local File Header so sequential ZIP64 parsers unambiguously expect 8-byte DD sizes.
        let lfh_extra_len: u16 = if self.always_zip64_dd { 20 } else { 0 };

        // Coalesce Local File Header (30 bytes + name + optional ZIP64 extra) into one write_all.
        self.header_buf.clear();
        self.header_buf.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        self.header_buf.extend_from_slice(&45u16.to_le_bytes());
        self.header_buf.extend_from_slice(&gp_flags.to_le_bytes());
        self.header_buf.extend_from_slice(&method.to_le_bytes());
        self.header_buf.extend_from_slice(&dos_time.to_le_bytes());
        self.header_buf.extend_from_slice(&dos_date.to_le_bytes());
        self.header_buf.extend_from_slice(&0u32.to_le_bytes()); // crc32 in data descriptor
        self.header_buf.extend_from_slice(&0u32.to_le_bytes()); // compressed size in data descriptor
        self.header_buf.extend_from_slice(&0u32.to_le_bytes()); // uncompressed size in data descriptor
        self.header_buf
            .extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        self.header_buf.extend_from_slice(&lfh_extra_len.to_le_bytes());
        self.header_buf.extend_from_slice(&name_bytes);
        if self.always_zip64_dd {
            self.header_buf.extend_from_slice(&0x0001u16.to_le_bytes());
            self.header_buf.extend_from_slice(&16u16.to_le_bytes());
            self.header_buf.extend_from_slice(&0u64.to_le_bytes()); // uncompressed size placeholder
            self.header_buf.extend_from_slice(&0u64.to_le_bytes()); // compressed size placeholder
        }
        self.writer.write_all(&self.header_buf)?;
        self.pos = self.pos.saturating_add(self.header_buf.len() as u64);

        let data_start = self.pos;
        let mut crc = Crc32Hasher::new();
        let mut uncompressed_size = 0u64;

        match level {
            ZipCompressionLevel::None => loop {
                let n = read_full_chunk(reader, &mut self.read_buf)?;
                if n == 0 {
                    break;
                }
                let chunk = &self.read_buf[..n];
                crc.update(chunk);
                self.writer.write_all(chunk)?;
                self.pos = self.pos.saturating_add(n as u64);
                uncompressed_size = uncompressed_size.saturating_add(n as u64);
                on_chunk(n as u64)?;
            },
            _ => {
                let first_n = read_full_chunk(reader, &mut self.read_buf)?;
                if first_n < STREAM_CHUNK_SIZE {
                    // Fast inline path for empty or small (< 512 KiB) files: zero thread/channel overhead.
                    let chunk = &self.read_buf[..first_n];
                    crc.update(chunk);
                    if self.inline_comp.as_ref().map(|(l, _)| *l) != Some(level) {
                        self.inline_comp =
                            Some((level, Compress::new(level.flate2_level(), false)));
                    }
                    let (_, comp) = self.inline_comp.as_mut().expect("initialized");
                    compress_raw_block(comp, chunk, &mut self.comp_buf, true)?;
                    self.writer.write_all(&self.comp_buf)?;
                    self.pos = self.pos.saturating_add(self.comp_buf.len() as u64);
                    uncompressed_size = first_n as u64;
                    if first_n > 0 {
                        on_chunk(first_n as u64)?;
                    }
                } else {
                    // Multi-threaded parallel Deflate pipeline for large (>= 512 KiB) files.
                    uncompressed_size = self.stream_parallel_deflate(
                        reader,
                        level,
                        &mut crc,
                        &mut on_chunk,
                    )?;
                }
            }
        }

        let compressed_size = self.pos.saturating_sub(data_start);
        let crc32 = crc.finalize();

        // Coalesce Data Descriptor into a single write_all call.
        let needs_zip64 = self.always_zip64_dd
            || compressed_size >= u64::from(u32::MAX)
            || uncompressed_size >= u64::from(u32::MAX);
        self.header_buf.clear();
        self.header_buf.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
        self.header_buf.extend_from_slice(&crc32.to_le_bytes());
        if needs_zip64 {
            self.header_buf.extend_from_slice(&compressed_size.to_le_bytes());
            self.header_buf.extend_from_slice(&uncompressed_size.to_le_bytes());
        } else {
            self.header_buf
                .extend_from_slice(&(compressed_size as u32).to_le_bytes());
            self.header_buf
                .extend_from_slice(&(uncompressed_size as u32).to_le_bytes());
        }
        self.writer.write_all(&self.header_buf)?;
        self.pos = self.pos.saturating_add(self.header_buf.len() as u64);

        self.entries.push(CentralDirRecord {
            name: name_bytes,
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            local_header_offset,
            dos_time,
            dos_date,
        });

        Ok(uncompressed_size)
    }

    /// Compresses a large (`>= 512 KiB`) stream across parallel SIMD worker threads while
    /// preserving exact chunk ordering, recycling I/O buffers, fast-skipping incompressible
    /// already-compressed data segments, and invoking `on_chunk` after every 512 KiB written.
    ///
    /// Expects the first full `STREAM_CHUNK_SIZE` bytes to already reside in `self.read_buf`.
    fn stream_parallel_deflate<R, F>(
        &mut self,
        reader: &mut R,
        level: ZipCompressionLevel,
        crc: &mut Crc32Hasher,
        on_chunk: &mut F,
    ) -> io::Result<u64>
    where
        R: io::Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        let workers = parallel_deflate_workers();
        let max_in_flight = workers * 2;

        let (work_tx, work_rx) = bounded::<(u64, Vec<u8>, usize, Vec<u8>)>(max_in_flight);
        let (done_tx, done_rx) =
            bounded::<io::Result<(u64, usize, Vec<u8>, Vec<u8>)>>(max_in_flight);
        let fast_store_mode = AtomicBool::new(false);
        let flate_lvl = level.flate2_level();

        thread::scope(|scope| {
            for _ in 0..workers {
                let rx = work_rx.clone();
                let tx = done_tx.clone();
                let fast_flag = &fast_store_mode;
                scope.spawn(move || {
                    let mut comp = Compress::new(flate_lvl, false);
                    let mut probe_buf = Vec::with_capacity(INCOMPRESSIBLE_PROBE_BYTES + 256);
                    let mut local_incomp_streak = 0u32;

                    while let Ok((seq, raw_buf, raw_len, mut out_buf)) = rx.recv() {
                        let slice = &raw_buf[..raw_len];

                        // Periodically probe 32 KiB every 8th chunk (4 MiB) when in fast-store mode
                        // so mixed-content files immediately resume Deflate on compressible sections.
                        let mut use_stored =
                            fast_flag.load(Ordering::Relaxed) && raw_len >= INCOMPRESSIBLE_PROBE_BYTES;
                        if use_stored && seq.is_multiple_of(8) {
                            let sample = &slice[..INCOMPRESSIBLE_PROBE_BYTES];
                            if compress_raw_block(&mut comp, sample, &mut probe_buf, false).is_ok()
                                && probe_buf.len() + (INCOMPRESSIBLE_PROBE_BYTES / 50)
                                    < INCOMPRESSIBLE_PROBE_BYTES
                            {
                                use_stored = false;
                                fast_flag.store(false, Ordering::Relaxed);
                                local_incomp_streak = 0;
                            }
                        }

                        let res = if use_stored {
                            emit_nonfinal_stored_blocks(slice, &mut out_buf);
                            Ok(())
                        } else {
                            let r = compress_raw_block(&mut comp, slice, &mut out_buf, false);
                            if r.is_ok() {
                                // If compressed output failed to save at least ~0.8%, emit clean
                                // stored blocks instead of bloated Huffman blocks and track streak.
                                if out_buf.len() + (raw_len >> 7) >= raw_len {
                                    emit_nonfinal_stored_blocks(slice, &mut out_buf);
                                    local_incomp_streak = local_incomp_streak.saturating_add(1);
                                    if local_incomp_streak >= 2 {
                                        fast_flag.store(true, Ordering::Relaxed);
                                    }
                                } else {
                                    local_incomp_streak = 0;
                                }
                            }
                            r
                        };

                        let msg = match res {
                            Ok(()) => Ok((seq, raw_len, raw_buf, out_buf)),
                            Err(e) => Err(e),
                        };
                        if tx.send(msg).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(work_rx);
            drop(done_tx);

            let out_cap = STREAM_CHUNK_SIZE + (STREAM_CHUNK_SIZE >> 9) + 128;
            let mut raw_pool: Vec<Vec<u8>> = (0..max_in_flight)
                .map(|_| vec![0u8; STREAM_CHUNK_SIZE])
                .collect();
            let mut out_pool: Vec<Vec<u8>> = (0..max_in_flight)
                .map(|_| Vec::with_capacity(out_cap))
                .collect();

            // Dispatch chunk 0 (already loaded in `self.read_buf`).
            let mut first_buf = raw_pool
                .pop()
                .unwrap_or_else(|| vec![0u8; STREAM_CHUNK_SIZE]);
            let first_out = out_pool.pop().unwrap_or_else(|| Vec::with_capacity(out_cap));
            first_buf.copy_from_slice(&self.read_buf);
            crc.update(&first_buf);

            let mut next_read_seq = 1u64;
            let mut next_write_seq = 0u64;
            let mut in_flight = 1usize;
            let mut eof = false;
            let mut uncompressed_total = 0u64;
            let mut ready: BTreeMap<u64, (usize, Vec<u8>)> = BTreeMap::new();

            if work_tx
                .send((0, first_buf, STREAM_CHUNK_SIZE, first_out))
                .is_err()
            {
                return Err(io::Error::other("parallel deflate worker closed"));
            }

            let mut work_tx_opt = Some(work_tx);

            let loop_res: io::Result<()> = (|| {
                while !eof || in_flight > 0 || !ready.is_empty() {
                    // Feed idle workers within a strictly bounded memory window (`in_flight + ready`),
                    // yielding promptly as soon as any compressed chunk is ready to commit to disk.
                    while !eof && (in_flight + ready.len()) < max_in_flight {
                        if in_flight >= workers
                            && (ready.contains_key(&next_write_seq) || !done_rx.is_empty())
                        {
                            break;
                        }
                        let mut buf = raw_pool
                            .pop()
                            .unwrap_or_else(|| vec![0u8; STREAM_CHUNK_SIZE]);
                        if buf.len() != STREAM_CHUNK_SIZE {
                            buf.resize(STREAM_CHUNK_SIZE, 0);
                        }
                        let n = read_full_chunk(reader, &mut buf)?;
                        if n == 0 {
                            eof = true;
                            raw_pool.push(buf);
                            work_tx_opt.take();
                            break;
                        }
                        crc.update(&buf[..n]);
                        if n < STREAM_CHUNK_SIZE {
                            eof = true;
                        }
                        let out_buf = out_pool
                            .pop()
                            .unwrap_or_else(|| Vec::with_capacity(out_cap));
                        if let Some(ref tx) = work_tx_opt {
                            tx.send((next_read_seq, buf, n, out_buf))
                                .map_err(|_| io::Error::other("parallel deflate worker closed"))?;
                            next_read_seq += 1;
                            in_flight += 1;
                        }
                        if eof {
                            work_tx_opt.take();
                        }
                    }

                    // Drain all immediately finished chunks; block for one only when needed to advance.
                    while let Ok(item) = done_rx.try_recv() {
                        let (seq, raw_len, mut raw_buf, comp_buf) = item?;
                        in_flight -= 1;
                        raw_buf.resize(STREAM_CHUNK_SIZE, 0);
                        raw_pool.push(raw_buf);
                        ready.insert(seq, (raw_len, comp_buf));
                    }

                    if !ready.contains_key(&next_write_seq)
                        && in_flight > 0
                        && (eof || (in_flight + ready.len()) >= workers)
                    {
                        if let Ok(item) = done_rx.recv() {
                            let (seq, raw_len, mut raw_buf, comp_buf) = item?;
                            in_flight -= 1;
                            raw_buf.resize(STREAM_CHUNK_SIZE, 0);
                            raw_pool.push(raw_buf);
                            ready.insert(seq, (raw_len, comp_buf));
                        }
                    }

                    // Write all contiguous in-order compressed chunks and report real written progress.
                    while let Some((raw_len, mut comp_buf)) = ready.remove(&next_write_seq) {
                        self.writer.write_all(&comp_buf)?;
                        self.pos = self.pos.saturating_add(comp_buf.len() as u64);
                        uncompressed_total = uncompressed_total.saturating_add(raw_len as u64);
                        comp_buf.clear();
                        out_pool.push(comp_buf);
                        on_chunk(raw_len as u64)?;
                        next_write_seq += 1;
                    }
                }
                Ok(())
            })();

            // Ensure channels drop immediately on error/cancel so scoped workers terminate cleanly.
            drop(work_tx_opt);
            drop(done_rx);

            loop_res?;
            self.writer.write_all(&EMPTY_FINAL_DEFLATE_BLOCK)?;
            self.pos = self
                .pos
                .saturating_add(EMPTY_FINAL_DEFLATE_BLOCK.len() as u64);
            Ok(uncompressed_total)
        })
    }

    /// Writes the Central Directory and End-of-Central-Directory (with ZIP64 when needed)
    /// and flushes the underlying writer.
    pub fn finish(mut self) -> io::Result<W> {
        let cd_offset = self.pos;
        let gp_flags: u16 = (1 << 3) | (1 << 11);
        let mut zip64_extra = Vec::with_capacity(24);
        let mut extra = Vec::with_capacity(32);

        for rec in &self.entries {
            zip64_extra.clear();
            let uncomp_field = if rec.uncompressed_size >= u64::from(u32::MAX) {
                zip64_extra.extend_from_slice(&rec.uncompressed_size.to_le_bytes());
                u32::MAX
            } else {
                rec.uncompressed_size as u32
            };
            let comp_field = if rec.compressed_size >= u64::from(u32::MAX) {
                zip64_extra.extend_from_slice(&rec.compressed_size.to_le_bytes());
                u32::MAX
            } else {
                rec.compressed_size as u32
            };
            let offset_field = if rec.local_header_offset >= u64::from(u32::MAX) {
                zip64_extra.extend_from_slice(&rec.local_header_offset.to_le_bytes());
                u32::MAX
            } else {
                rec.local_header_offset as u32
            };

            extra.clear();
            if !zip64_extra.is_empty() {
                extra.extend_from_slice(&0x0001u16.to_le_bytes());
                extra.extend_from_slice(&(zip64_extra.len() as u16).to_le_bytes());
                extra.extend_from_slice(&zip64_extra);
            }

            let ver_needed: u16 = if self.always_zip64_dd || !extra.is_empty() {
                45
            } else {
                20
            };
            self.header_buf.clear();
            self.header_buf.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            self.header_buf.extend_from_slice(&ver_needed.to_le_bytes());
            self.header_buf.extend_from_slice(&ver_needed.to_le_bytes());
            self.header_buf.extend_from_slice(&gp_flags.to_le_bytes());
            self.header_buf.extend_from_slice(&rec.method.to_le_bytes());
            self.header_buf.extend_from_slice(&rec.dos_time.to_le_bytes());
            self.header_buf.extend_from_slice(&rec.dos_date.to_le_bytes());
            self.header_buf.extend_from_slice(&rec.crc32.to_le_bytes());
            self.header_buf.extend_from_slice(&comp_field.to_le_bytes());
            self.header_buf.extend_from_slice(&uncomp_field.to_le_bytes());
            self.header_buf
                .extend_from_slice(&(rec.name.len() as u16).to_le_bytes());
            self.header_buf
                .extend_from_slice(&(extra.len() as u16).to_le_bytes());
            self.header_buf.extend_from_slice(&0u16.to_le_bytes()); // comment len
            self.header_buf.extend_from_slice(&0u16.to_le_bytes()); // disk start
            self.header_buf.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            self.header_buf.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            self.header_buf.extend_from_slice(&offset_field.to_le_bytes());
            self.header_buf.extend_from_slice(&rec.name);
            self.header_buf.extend_from_slice(&extra);
            self.writer.write_all(&self.header_buf)?;
            self.pos = self.pos.saturating_add(self.header_buf.len() as u64);
        }

        let cd_size = self.pos.saturating_sub(cd_offset);
        let entry_count = self.entries.len() as u64;

        let needs_zip64_eocd = entry_count >= u64::from(u16::MAX)
            || cd_size >= u64::from(u32::MAX)
            || cd_offset >= u64::from(u32::MAX);

        self.header_buf.clear();
        if needs_zip64_eocd {
            let zip64_eocd_offset = self.pos;
            // ZIP64 End of Central Directory Record
            self.header_buf.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
            self.header_buf.extend_from_slice(&44u64.to_le_bytes());
            self.header_buf.extend_from_slice(&45u16.to_le_bytes());
            self.header_buf.extend_from_slice(&45u16.to_le_bytes());
            self.header_buf.extend_from_slice(&0u32.to_le_bytes());
            self.header_buf.extend_from_slice(&0u32.to_le_bytes());
            self.header_buf.extend_from_slice(&entry_count.to_le_bytes());
            self.header_buf.extend_from_slice(&entry_count.to_le_bytes());
            self.header_buf.extend_from_slice(&cd_size.to_le_bytes());
            self.header_buf.extend_from_slice(&cd_offset.to_le_bytes());

            // ZIP64 End of Central Directory Locator
            self.header_buf.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
            self.header_buf.extend_from_slice(&0u32.to_le_bytes());
            self.header_buf.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
            self.header_buf.extend_from_slice(&1u32.to_le_bytes());
        }

        // Standard End of Central Directory Record
        let eocd_count = entry_count.min(u64::from(u16::MAX)) as u16;
        let eocd_cd_size = cd_size.min(u64::from(u32::MAX)) as u32;
        let eocd_cd_offset = cd_offset.min(u64::from(u32::MAX)) as u32;
        self.header_buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        self.header_buf.extend_from_slice(&0u16.to_le_bytes());
        self.header_buf.extend_from_slice(&0u16.to_le_bytes());
        self.header_buf.extend_from_slice(&eocd_count.to_le_bytes());
        self.header_buf.extend_from_slice(&eocd_count.to_le_bytes());
        self.header_buf.extend_from_slice(&eocd_cd_size.to_le_bytes());
        self.header_buf.extend_from_slice(&eocd_cd_offset.to_le_bytes());
        self.header_buf.extend_from_slice(&0u16.to_le_bytes());
        let tail = std::mem::take(&mut self.header_buf);
        self.write_tracked(&tail)?;

        self.writer.flush()?;
        self.finished = true;
        Ok(self.writer)
    }

    /// Current byte position in the output archive (O(1), does not flush buffers).
    #[must_use]
    pub const fn bytes_written(&self) -> u64 {
        self.pos
    }

    /// Number of entries written so far.
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Mutable access to the underlying writer.
    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// Consumes this writer and returns the underlying stream WITHOUT writing a Central Directory
    /// (used to cleanly `abort()` a remote write stream on cancellation or error).
    pub fn into_inner(self) -> W {
        self.writer
    }
}

/// Seekable streaming ZIP64 writer preserving rollback support (`rewind_to`) for local/UNC
/// backup checkpoints and `.xlsx` export.
pub struct ZipStreamWriter<W: Write + Seek> {
    inner: StreamingZipWriter<W>,
}

impl<W: Write + Seek> ZipStreamWriter<W> {
    /// Creates a new ZIP writer wrapping `writer`.
    pub fn new(writer: W) -> Self {
        Self {
            inner: StreamingZipWriter::with_zip64_descriptors(writer, false),
        }
    }

    /// Writes a small in-memory slice as a ZIP entry.
    pub fn write_bytes(
        &mut self,
        archive_path: &str,
        data: &[u8],
        level: ZipCompressionLevel,
    ) -> io::Result<()> {
        self.inner.write_bytes(archive_path, data, level)
    }

    /// Streams an entry from `reader` in chunks, invoking `on_chunk(bytes_processed)`.
    pub fn write_stream<R, F>(
        &mut self,
        archive_path: &str,
        reader: &mut R,
        level: ZipCompressionLevel,
        on_chunk: F,
    ) -> io::Result<u64>
    where
        R: io::Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        self.inner.write_stream(archive_path, reader, level, on_chunk)
    }

    /// Writes the Central Directory and End-of-Central-Directory and flushes `writer`.
    pub fn finish(self) -> io::Result<W> {
        self.inner.finish()
    }

    /// Current byte position in the output archive (O(1), does not flush buffers).
    pub fn position(&mut self) -> io::Result<u64> {
        Ok(self.inner.pos)
    }

    /// Flushes and rewinds the underlying writer to `pos` (used on entry rollback).
    pub fn rewind_to(&mut self, pos: u64) -> io::Result<()> {
        self.inner.writer.flush()?;
        self.inner.writer.seek(SeekFrom::Start(pos))?;
        self.inner.pos = pos;
        Ok(())
    }

    /// Mutable access to the underlying writer (e.g. to truncate on rollback).
    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.inner.writer
    }
}


