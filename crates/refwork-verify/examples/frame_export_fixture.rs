//! Generate only synthetic operator inputs for the joint CLI acceptance run.
use serde_json::json;
use std::{fs, path::PathBuf};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("output directory required")?,
    );
    fs::create_dir(&dir)?;
    fs::write(dir.join("cartridge.bin"), xtask::build_synth_rom())?;
    // Derive counter coordinate from the synthetic assembler source. Choose the
    // stable byte beyond the generated program's working tables, in untouched RAM.
    let asm = include_str!("../../../xtask/asm/synth.s65");
    let counter = asm
        .lines()
        .find(|s| s.starts_with("FRAME_CTR "))
        .ok_or("counter symbol")?
        .split('$')
        .nth(1)
        .ok_or("counter value")?
        .trim();
    let counter = usize::from_str_radix(counter, 16)?;
    let stable = 0x20000 - 1;
    let map = json!({"schema_version":1,"kind":"feature-map","meta":{"name":"synthetic-export","workload":"synthetic","game_revision":"synthetic","version":1},"regions":[{"name":"wram","size":0x20000}],"features":[{"name":"constant","region":"wram","offset":stable,"type":"u8","semantics":"opaque","stability":"stable"},{"name":"tick","region":"wram","offset":counter,"type":"u16le","semantics":"counter","stability":"volatile"}]});
    fs::write(
        dir.join("feature-map.yaml"),
        serde_json::to_vec_pretty(&map)?,
    )?;
    fs::write(
        dir.join("trace.padlog"),
        "padlog v1\n0000\n0000\n0000\n0000\n0000\n0000\n",
    )?;
    Ok(())
}
