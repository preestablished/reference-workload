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
fn reject_alias(out: &Path, inputs: &[&Path]) -> Result<(), ExportError> {
    let metadata = match fs::metadata(out) {
        Ok(m) if m.is_file() => Some(m),
        Ok(_) => return Err(ExportError::input("invalid output")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if fs::symlink_metadata(out).is_ok() {
                return Err(ExportError::input("invalid output"));
            }
            None
        }
        Err(e) => return Err(io_error(e)),
    };
    let resolved = if metadata.is_some() {
        out.canonicalize().map_err(io_error)?
    } else {
        out.to_path_buf()
    };
    for input in inputs {
        if resolved == input.canonicalize().map_err(io_error)? {
            return Err(ExportError::input("output aliases input"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Some(a) = &metadata {
                let b = fs::metadata(input).map_err(io_error)?;
                if a.dev() == b.dev() && a.ino() == b.ino() {
                    return Err(ExportError::input("output aliases input"));
                }
            }
        }
    }
    Ok(())
}
struct Temporary {
    dir: PathBuf,
    file: Option<PathBuf>,
}
impl Drop for Temporary {
    fn drop(&mut self) {
        if let Some(path) = &self.file {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(&self.dir);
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
    };
    let mut core = ScopedCore::from_buffers(cart, regions);
    let total = if options.frames > 0 {
        options.frames
    } else {
        script.len() as u64
    };
    let mut fb = Box::new([0; FB_BYTES]);
    let mut chain = [0; 32];
    let mut attempt = 0u64;
    let (mut temp, file) = loop {
        let dir = out.with_file_name(format!(
            ".frame-export-stage-{}-{attempt}",
            std::process::id()
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                attempt = attempt.checked_add(1).ok_or_else(|| io_error(()))?;
                continue;
            }
            Err(e) => return Err(io_error(e)),
        }
        let mut temp = Temporary { dir, file: None };
        // A filesystem may equate distinct spellings. Never write rows into the destination entry.
        if out.is_dir() {
            attempt = attempt.checked_add(1).ok_or_else(|| io_error(()))?;
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temp.dir, fs::Permissions::from_mode(0o700)).map_err(io_error)?;
        }
        let path = temp.dir.join("rows.tmp");
        temp.file = Some(path.clone());
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(io_error)?;
        break (temp, file);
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
    fs::rename(temp.file.as_ref().expect("temporary is armed"), &out).map_err(io_error)?;
    temp.file = None;
    Ok(FrameExportSummaryV1 {
        schema_version: 1,
        frames: total,
        chain_hash: blake3::Hash::from(chain).to_hex().to_string(),
        projection: projector.projection_id(),
    })
}
