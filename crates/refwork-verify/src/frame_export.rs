//! Streaming power-on frame export. Diagnostics expose only frame and declared feature names.
pub use crate::projection::{FrameProjection, FrameProjector};
use refwork_emu::{Cartridge, ScopedCore, ScopedRegionBuffers, FB_BYTES, WRAM_INIT_BYTE};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct ExportError {
    pub code: i32,
    pub message: String,
}
impl ExportError {
    pub(crate) fn input(message: &str) -> Self {
        Self {
            code: 2,
            message: message.into(),
        }
    }
}
impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ExportError {}
fn io_error(_: impl std::fmt::Debug) -> ExportError {
    ExportError {
        code: 1,
        message: "frame export I/O error".into(),
    }
}

pub struct FrameExportOptions {
    pub rom: PathBuf,
    pub map: PathBuf,
    pub padlog: PathBuf,
    pub out: PathBuf,
    pub frames: u64,
}
#[derive(Debug, Serialize)]
pub struct FrameRowV1 {
    pub frame: u64,
    pub proj_hash: String,
    pub feat_digest: String,
    pub wram_digest: String,
    pub stable: BTreeMap<String, Value>,
    pub volatile: BTreeMap<String, Value>,
}
#[derive(Debug, Serialize)]
pub struct FrameExportSummaryV1 {
    pub schema_version: u32,
    pub frames: u64,
    pub chain_hash: String,
    pub projection: String,
}

/// Reject aliases by resolved name and, on Unix, device/inode identity.
pub fn reject_alias(out: &Path, inputs: &[&Path]) -> Result<(), ExportError> {
    let resolved = if out.exists() {
        if !fs::metadata(out).map_err(io_error)?.is_file() {
            return Err(ExportError::input("invalid output"));
        }
        out.canonicalize().map_err(io_error)?
    } else {
        out.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(io_error)?
            .join(
                out.file_name()
                    .ok_or_else(|| ExportError::input("invalid output"))?,
            )
    };
    for input in inputs {
        if resolved == input.canonicalize().map_err(io_error)? {
            return Err(ExportError::input("output aliases input"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(a) = fs::metadata(out) {
                let b = fs::metadata(input).map_err(io_error)?;
                if a.dev() == b.dev() && a.ino() == b.ino() {
                    return Err(ExportError::input("output aliases input"));
                }
            }
        }
    }
    Ok(())
}
struct Temporary(Option<PathBuf>);
impl Drop for Temporary {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn export_frames(options: &FrameExportOptions) -> Result<FrameExportSummaryV1, ExportError> {
    let spelling = options.out.as_os_str().as_encoded_bytes();
    if spelling.ends_with(b"/") || spelling.ends_with(b"/.") {
        return Err(ExportError::input("invalid output"));
    }
    #[cfg(windows)]
    if spelling.ends_with(b"\\") || spelling.ends_with(b"\\.") {
        return Err(ExportError::input("invalid output"));
    }
    let parent = options
        .out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let out = parent.canonicalize().map_err(io_error)?.join(
        options
            .out
            .file_name()
            .ok_or_else(|| ExportError::input("invalid output"))?,
    );
    reject_alias(&out, &[&options.rom, &options.map, &options.padlog])?;
    let projector = FrameProjector::compile(&fs::read(&options.map).map_err(io_error)?)?;
    let bytes = fs::read(&options.padlog).map_err(io_error)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| ExportError::input("invalid padlog"))?;
    let script = refwork_script::parse(text).map_err(|_| ExportError::input("invalid padlog"))?;
    let cart = Cartridge::from_rom(fs::read(&options.rom).map_err(io_error)?, None)
        .map_err(|_| ExportError::input("invalid cartridge"))?;
    let mut wram = Box::new([WRAM_INIT_BYTE; 0x20000]);
    let mut vram = Box::new([0; 0x10000]);
    let regions = ScopedRegionBuffers {
        wram: &mut wram,
        vram: &mut vram,
        sram: None,
    };
    let mut core = ScopedCore::from_buffers(cart, regions)
        .map_err(|_| ExportError::input("invalid cartridge"))?;
    let total = if options.frames > 0 {
        options.frames
    } else {
        script.len() as u64
    };
    let mut fb = Box::new([0; FB_BYTES]);
    let mut chain = [0; 32];
    let mut attempt = 0u64;
    let (mut temp, file) = loop {
        let path = out.with_file_name(format!(
            ".frame-export-{}-{attempt}.tmp",
            std::process::id()
        ));
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .zip(out.file_name().and_then(|s| s.to_str()))
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            attempt = attempt.checked_add(1).ok_or_else(|| io_error(()))?;
            continue;
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => break (Temporary(Some(path)), file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                attempt = attempt.checked_add(1).ok_or_else(|| io_error(()))?
            }
            Err(e) => return Err(io_error(e)),
        }
    };
    let mut writer = BufWriter::new(file);
    for frame in 0..total {
        let pad = usize::try_from(frame)
            .ok()
            .and_then(|i| script.frames.get(i))
            .copied()
            .or_else(|| script.frames.last().copied())
            .unwrap_or(0);
        core.run_one_frame(pad);
        if core.fault().is_some() {
            return Err(ExportError {
                code: 1,
                message: format!("emulator fault at frame {frame}"),
            });
        }
        core.blit_completed_frame(&mut fb);
        chain = refwork_hash::chain_update(&chain, &refwork_hash::frame_hash(core.wram(), &fb[..]));
        let p = projector.project_wram(core.wram()).map_err(|mut e| {
            e.message = format!("frame {frame}: {}", e.message);
            e
        })?;
        let row = FrameRowV1 {
            frame,
            proj_hash: p.proj_hash,
            feat_digest: p.feat_digest,
            wram_digest: p.wram_digest,
            stable: p.stable,
            volatile: p.volatile,
        };
        serde_json::to_writer(&mut writer, &row).map_err(io_error)?;
        writer.write_all(b"\n").map_err(io_error)?;
    }
    writer.flush().map_err(io_error)?;
    writer.get_ref().sync_all().map_err(io_error)?;
    fs::rename(temp.0.as_ref().expect("temporary is armed"), &out).map_err(io_error)?;
    temp.0 = None;
    Ok(FrameExportSummaryV1 {
        schema_version: 1,
        frames: total,
        chain_hash: blake3::Hash::from(chain).to_hex().to_string(),
        projection: projector.projection_id(),
    })
}
