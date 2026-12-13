#[path = "support/projection_cases.rs"]
mod projection_cases;
use refwork_verify::{
    frame_export::{export_frames, FrameExportOptions},
    FrameProjector,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn map() -> Value {
    let counter = include_str!("../../../xtask/asm/synth.s65")
        .lines()
        .find(|line| line.starts_with("FRAME_CTR "))
        .unwrap()
        .split('$')
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let counter = usize::from_str_radix(counter, 16).unwrap();
    json!({"schema_version":1,"kind":"feature-map","meta":{"name":"synthetic","workload":"metadata_identity_sentinel","game_revision":"synthetic","version":1},"regions":[{"name":"wram","size":131072}],"features":[{"name":"constant","region":"wram","offset":131071,"type":"u8","stability":"stable","semantics":"opaque"},{"name":"tick","region":"wram","offset":counter,"type":"u16le","stability":"volatile","semantics":"counter"}]})
}
fn bundle(dir: &Path) {
    fs::write(dir.join("cartridge.bin"), xtask::build_synth_rom()).unwrap();
    fs::write(dir.join("map.yaml"), serde_json::to_vec(&map()).unwrap()).unwrap();
    fs::write(dir.join("trace.padlog"), "padlog v1\n0001\n0080\n0400\n").unwrap();
}
fn cli(dir: &Path, output: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_refwork-verify"))
        .args(["frame-export", "--rom"])
        .arg(dir.join("cartridge.bin"))
        .arg("--map")
        .arg(dir.join("map.yaml"))
        .arg("--padlog")
        .arg(dir.join("trace.padlog"))
        .arg("--out")
        .arg(output)
        .args(extra)
        .env_remove("REFWORK_NONDET_TEST")
        .output()
        .unwrap()
}
fn summary(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    let text = std::str::from_utf8(&out.stdout).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.starts_with("{\"schema_version\":1,\"frames\":"));
    serde_json::from_str(text).unwrap()
}
#[test]
fn replay_chain_frames_and_deterministic_cli() {
    let d = tempfile::tempdir().unwrap();
    bundle(d.path());
    let p = d.path();
    let out = p.join("rows.jsonl");
    for (flags, n) in [
        (vec![], 3),
        (vec!["--frames", "0"], 3),
        (vec!["--frames", "1"], 1),
        (vec!["--frames", "2"], 2),
        (vec!["--frames", "5"], 5),
    ] {
        let s = summary(&cli(p, &out, &flags));
        let bytes = fs::read(&out).unwrap();
        let again = summary(&cli(p, &p.join("again.jsonl"), &flags));
        assert_eq!(bytes, fs::read(p.join("again.jsonl")).unwrap());
        assert_eq!(s, again);
        let text = std::str::from_utf8(&bytes).unwrap();
        let rows: Vec<Value> = text
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), n);
        assert_eq!(s["frames"], n);
        for (i, (line, row)) in text.lines().zip(&rows).enumerate() {
            assert!(line.starts_with(&format!("{{\"frame\":{i},\"proj_hash\":")));
            assert_eq!(row.as_object().unwrap().len(), 6);
            assert_eq!(row["frame"], i);
            assert_eq!(row["stable"].as_object().unwrap().len(), 1);
            assert_eq!(row["volatile"].as_object().unwrap().len(), 1);
            let mut h = blake3::Hasher::new();
            h.update(b"refwork.frame-export.features.v1");
            h.update(
                format!(
                    "{{\"stable\":{},\"volatile\":{}}}",
                    row["stable"], row["volatile"]
                )
                .as_bytes(),
            );
            assert_eq!(row["feat_digest"], h.finalize().to_hex().as_str());
        }
        let dr = Command::new(env!("CARGO_BIN_EXE_refwork-verify"))
            .args(["double-run", "--rom"])
            .arg(p.join("cartridge.bin"))
            .arg("--script")
            .arg(p.join("trace.padlog"))
            .args(["--frames", &n.to_string(), "--report"])
            .arg(p.join("double.json"))
            .env_remove("REFWORK_NONDET_TEST")
            .output()
            .unwrap();
        assert!(dr.status.success());
        let report: Value =
            serde_json::from_slice(&fs::read(p.join("double.json")).unwrap()).unwrap();
        assert_eq!(s["chain_hash"], report["chain_a"]);
    }
    fs::write(p.join("trace.padlog"), "padlog v1\n").unwrap();
    let s = summary(&cli(p, &out, &[]));
    assert_eq!(s["frames"], 0);
    assert_eq!(s["chain_hash"], "0".repeat(64));
    assert_eq!(fs::read(&out).unwrap(), b"");
    assert_eq!(summary(&cli(p, &out, &["--frames", "2"]))["frames"], 2);
    // Advisory cartridge identities have no influence on replay or output.
    let mut previous = None;
    for header in [
        "".into(),
        format!(" rom={}", "0".repeat(64)),
        format!(" rom={}", "a".repeat(64)),
    ] {
        fs::write(p.join("trace.padlog"), format!("padlog v1{header}\n0000\n")).unwrap();
        let s = summary(&cli(p, &out, &[]));
        let bytes = fs::read(&out).unwrap();
        if let Some((prev_s, prev_b)) = &previous {
            assert_eq!(&s, prev_s);
            assert_eq!(&bytes, prev_b);
        }
        previous = Some((s, bytes));
    }
}
#[test]
fn exact_decoding_guards_and_digest_independence() {
    let cases = projection_cases::cases();
    let c = &cases[0];
    let yaml = c["yaml"].as_str().unwrap();
    let mut w: Vec<_> = c["wram"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    let p = FrameProjector::compile(yaml.as_bytes()).unwrap();
    let a = p.project_wram(&w).unwrap();
    for (i, value) in [
        255i64,
        32769,
        32769,
        2147483649,
        2147483649,
        -128,
        -32768,
        -32768,
        -2147483648,
        -2147483648,
        129,
        32769,
        2147483649,
        42,
        1234,
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(a.stable[&format!("field_{i}")], *value);
    }
    assert_eq!(a.stable["masked"], Value::Null);
    let m: Value = serde_json::from_str(yaml).unwrap();
    let offset = m["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "tick")
        .unwrap()["offset"]
        .as_u64()
        .unwrap() as usize;
    w[offset] += 1;
    let b = p.project_wram(&w).unwrap();
    assert_eq!(a.proj_hash, b.proj_hash);
    assert_ne!(a.feat_digest, b.feat_digest);
    w[offset + 1] += 1;
    let c = p.project_wram(&w).unwrap();
    assert_ne!(b.proj_hash, c.proj_hash);
    assert_eq!(b.feat_digest, c.feat_digest);
    w[255] += 1;
    let d = p.project_wram(&w).unwrap();
    assert_eq!(c.proj_hash, d.proj_hash);
    assert_eq!(c.feat_digest, d.feat_digest);
    assert_ne!(c.wram_digest, d.wram_digest);
    let mut fb = vec![0; 32];
    let before = refwork_hash::frame_hash(&w, &fb);
    fb[0] = 1;
    assert_ne!(before, refwork_hash::frame_hash(&w, &fb));
    assert_eq!(d.proj_hash, p.project_wram(&w).unwrap().proj_hash);
    // Every guard reads the underlying decoded value, even when its own guard is false.
    let mut m = map();
    m["features"] = json!([
       {"name":"flag","region":"wram","offset":0,"type":"u32be","semantics":"opaque","stability":"stable"},
       {"name":"signed","region":"wram","offset":4,"type":"i32le","semantics":"opaque","stability":"stable","valid_when":{"feature":"flag","op":"eq","value":0}},
       {"name":"bcd","region":"wram","offset":8,"type":"bcd16le","semantics":"opaque","stability":"stable","valid_when":{"feature":"signed","op":"eq","value":-2147483648}},
       {"name":"masked_bcd","region":"wram","offset":10,"type":"bcd8","semantics":"opaque","stability":"volatile","valid_when":{"feature":"flag","op":"lt","value":0}}
    ]);
    let p = FrameProjector::compile(&serde_json::to_vec(&m).unwrap()).unwrap();
    let mut w = vec![0; 131072];
    w[0] = 128;
    w[7] = 128;
    w[8] = 0x34;
    w[9] = 0x12;
    w[10] = 0xff;
    let a = p.project_wram(&w).unwrap();
    assert_eq!(a.stable["signed"], Value::Null);
    assert_eq!(a.stable["bcd"], 1234);
    assert_eq!(a.volatile["masked_bcd"], Value::Null);
    w[8] = 0xff;
    let err = p.project_wram(&w).unwrap_err();
    assert_eq!(err.code, 1);
    assert!(err.message.contains("bcd"));
    assert!(!err.message.contains("255"));
    m["features"][2]["valid_when"]["value"] = json!(-1);
    let p = FrameProjector::compile(&serde_json::to_vec(&m).unwrap()).unwrap();
    assert_eq!(p.project_wram(&w).unwrap().stable["bcd"], Value::Null);
    m["features"][3]["valid_when"] = json!({"feature":"bcd","op":"eq","value":0});
    let p = FrameProjector::compile(&serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(p.project_wram(&w).is_err());
    // Full-slice bytes fingerprints distinguish equal-XOR data.
    let mut w = vec![0; 256];
    let a = FrameProjector::compile(yaml.as_bytes()).unwrap();
    // Populate valid BCD before using the shared vector.
    w.copy_from_slice(
        &cases[0]["wram"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u8)
            .collect::<Vec<_>>(),
    );
    let mm: Value = serde_json::from_str(yaml).unwrap();
    let bytes_offset = mm["features"][15]["offset"].as_u64().unwrap() as usize;
    let first = a.project_wram(&w).unwrap();
    w[bytes_offset] ^= 1;
    w[bytes_offset + 1] ^= 1;
    assert_ne!(
        first.stable["field_15"],
        a.project_wram(&w).unwrap().stable["field_15"]
    );
}
#[test]
fn aliases_and_private_failures_preserve_inputs_and_old_output() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    bundle(p);
    for role in ["cartridge.bin", "map.yaml", "trace.padlog"] {
        let input = p.join(role);
        let before = fs::read(&input).unwrap();
        for kind in 0..3 {
            let alias = p.join("alias");
            if alias.exists() {
                fs::remove_file(&alias).unwrap();
            }
            let output = match kind {
                0 => input.clone(),
                1 => {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&input, &alias).unwrap();
                    alias.clone()
                }
                _ => {
                    fs::hard_link(&input, &alias).unwrap();
                    alias.clone()
                }
            };
            let r = cli(p, &output, &[]);
            assert_eq!(r.status.code(), Some(2));
            assert!(r.stdout.is_empty());
            assert_eq!(fs::read(&input).unwrap(), before);
        }
    }
    let out = p.join("rows.jsonl");
    fs::write(&out, b"old output").unwrap();
    let base = map();
    let mut malformed = vec![b"features: [ private_yaml_sentinel".to_vec()];
    let mut add = |m: Value| malformed.push(serde_json::to_vec(&m).unwrap());
    let mut m = base.clone();
    let region = m["regions"][0].clone();
    m["regions"].as_array_mut().unwrap().push(region);
    add(m);
    for literal in [
        json!(u64::MAX),
        json!(9223372036854775808u64),
        json!("0x8000000000000000"),
    ] {
        let mut m = base.clone();
        m["features"][0]["valid_when"] = json!({"feature":"constant","op":"eq","value":literal});
        add(m);
        let mut offset_map = base.clone();
        offset_map["features"][0]["offset"] = literal;
        add(offset_map);
    }
    for (key, value) in [
        ("region", json!("unavailable")),
        ("offset", json!(-1)),
        ("offset", json!(131072)),
        ("width", json!(2)),
    ] {
        let mut m = base.clone();
        m["features"][0][key] = value;
        add(m);
    }
    let mut m = base.clone();
    m["features"][0]["type"] = json!("bytes");
    m["features"][0]["width"] = json!(65536);
    add(m);
    for bytes in malformed {
        fs::write(p.join("map.yaml"), bytes).unwrap();
        let r = cli(p, &out, &[]);
        assert_eq!(r.status.code(), Some(2));
        assert!(r.stdout.is_empty());
        assert_eq!(fs::read(&out).unwrap(), b"old output");
        let text = String::from_utf8_lossy(&r.stderr);
        for forbidden in [
            "metadata_identity_sentinel",
            "private_yaml_sentinel",
            p.to_str().unwrap(),
            "131071",
        ] {
            assert!(!text.contains(forbidden));
        }
        assert!(!fs::read_dir(p).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".frame-export")));
    }
    bundle(p);
    fs::write(
        p.join("trace.padlog"),
        "padlog v1\nprivate_padlog_sentinel\n",
    )
    .unwrap();
    let r = cli(p, &out, &[]);
    assert_eq!(r.status.code(), Some(2));
    assert!(r.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&r.stderr).contains("private_padlog"));
    bundle(p);
    fs::write(p.join("cartridge.bin"), b"bad_cartridge_sentinel").unwrap();
    assert_eq!(cli(p, &out, &[]).status.code(), Some(2));
    bundle(p);
    for extra in [
        vec!["--frames", "oops"],
        vec!["--out", "x"],
        vec!["--unknown", "x"],
        vec!["--frames"],
    ] {
        assert_eq!(cli(p, &out, &extra).status.code(), Some(2));
    }
    assert_eq!(fs::read(&out).unwrap(), b"old output");
    // A missing output parent is an I/O failure before replay.
    let mut m = base;
    m["features"][0]["type"] = json!("bcd8");
    fs::write(p.join("map.yaml"), serde_json::to_vec(&m).unwrap()).unwrap();
    let options = FrameExportOptions {
        rom: p.join("cartridge.bin"),
        map: p.join("map.yaml"),
        padlog: p.join("trace.padlog"),
        out: p.join("absent").join("rows"),
        frames: 1,
    };
    let err = export_frames(&options).unwrap_err();
    assert_eq!(err.code, 1);
    assert_eq!(err.message, "frame export I/O error");
}

#[test]
fn runtime_fault_and_bcd_failures_preserve_output_and_remove_temporaries() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    bundle(p);
    let out = p.join("rows.jsonl");
    fs::write(&out, b"old").unwrap();
    let mut rom = xtask::build_synth_rom();
    rom[0] = 0xdb;
    fs::write(p.join("cartridge.bin"), rom).unwrap();
    let r = cli(p, &out, &["--frames", "1"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(r.stdout.is_empty());
    assert!(String::from_utf8_lossy(&r.stderr).contains("frame 0"));
    assert_eq!(fs::read(&out).unwrap(), b"old");
    bundle(p);
    let mut m = map();
    m["features"][1]["type"] = json!("bcd16le");
    fs::write(p.join("map.yaml"), serde_json::to_vec(&m).unwrap()).unwrap();
    let r = cli(p, &out, &["--frames", "20"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(r.stdout.is_empty());
    let err = String::from_utf8_lossy(&r.stderr);
    assert!(err.contains("frame ") && err.contains("feature tick"));
    assert!(!err.contains(p.to_str().unwrap()));
    assert_eq!(fs::read(&out).unwrap(), b"old");
    assert!(!fs::read_dir(p).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".frame-export")));
}

#[test]
fn temporary_names_never_own_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    bundle(dir.path());
    let out = dir
        .path()
        .join(format!(".frame-export-{}-0.tmp", std::process::id()));
    let summary = export_frames(&FrameExportOptions {
        rom: dir.path().join("cartridge.bin"),
        map: dir.path().join("map.yaml"),
        padlog: dir.path().join("trace.padlog"),
        out: out.clone(),
        frames: 1,
    })
    .unwrap();
    assert_eq!(summary.frames, 1);
    assert_eq!(fs::read_to_string(out).unwrap().lines().count(), 1);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
}

#[test]
fn invalid_text_and_output_types_fail_before_publication() {
    let dir = tempfile::tempdir().unwrap();
    bundle(dir.path());
    let out = dir.path().join("rows");
    fs::write(&out, b"old output").unwrap();
    fs::write(dir.path().join("trace.padlog"), b"padlog v1\n\xff\n").unwrap();
    let result = cli(dir.path(), &out, &[]);
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    assert_eq!(fs::read(&out).unwrap(), b"old output");
    assert!(String::from_utf8_lossy(&result.stderr).contains("invalid padlog"));
    bundle(dir.path());
    assert_eq!(cli(dir.path(), dir.path(), &[]).status.code(), Some(2));
    for spelling in [
        format!("{}/.", out.display()),
        format!("{}/", out.display()),
    ] {
        assert_eq!(
            cli(dir.path(), Path::new(&spelling), &[]).status.code(),
            Some(2)
        );
        assert_eq!(fs::read(&out).unwrap(), b"old output");
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let result = Command::new(env!("CARGO_BIN_EXE_refwork-verify"))
            .arg("frame-export")
            .arg(std::ffi::OsString::from_vec(
                b"private-argument-\xff".to_vec(),
            ))
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(!String::from_utf8_lossy(&result.stderr).contains("private-argument"));
        assert!(!String::from_utf8_lossy(&result.stderr).contains("panicked"));
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn original_hex_literals_and_signed_guard_boundaries_are_checked() {
    for literal in ["0x+8", "0x-1", "0X+8", "0x"] {
        let mut m = map();
        m["features"][0]["offset"] = json!(literal);
        assert!(FrameProjector::compile(&serde_json::to_vec(&m).unwrap()).is_err());
    }
    let mut m = map();
    m["features"] = json!([
        {"name":"source","region":"wram","offset":0,"type":"i8","stability":"stable","semantics":"opaque"},
        {"name":"guarded","region":"wram","offset":1,"type":"u8","stability":"stable","semantics":"opaque","valid_when":{"feature":"source","op":"gt","value":i64::MIN}}
    ]);
    for (op, expected) in [
        ("gt", json!(42)),
        ("lt", Value::Null),
        ("eq", Value::Null),
        ("ne", json!(42)),
    ] {
        m["features"][1]["valid_when"]["op"] = json!(op);
        let projector = FrameProjector::compile(&serde_json::to_vec(&m).unwrap()).unwrap();
        let row = projector.project_wram(&[128, 42]).unwrap();
        assert_eq!(row.stable["source"], -128);
        assert_eq!(row.stable["guarded"], expected);
    }
    m["features"][1]["valid_when"]["value"] = json!("0x-1");
    assert!(FrameProjector::compile(&serde_json::to_vec(&m).unwrap()).is_err());
}

#[test]
fn extension_holds_a_pad_that_changes_synthetic_replay_state() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    bundle(p);
    let mut rom = xtask::build_synth_rom();
    // Enter native mode, repeatedly latch/read one controller bit and store it.
    let program = [
        0x78, 0x18, 0xfb, 0xe2, 0x20, 0xa9, 0x01, 0x8d, 0x16, 0x40, 0x9c, 0x16, 0x40, 0xad, 0x16,
        0x40, 0x8d, 0x00, 0x00, 0x4c, 0x05, 0x80,
    ];
    rom[..program.len()].copy_from_slice(&program);
    fs::write(p.join("cartridge.bin"), rom).unwrap();
    let out = p.join("rows");
    fs::write(p.join("trace.padlog"), "padlog v1\n0fff\n").unwrap();
    let held = summary(&cli(p, &out, &["--frames", "3"]));
    fs::write(p.join("trace.padlog"), "padlog v1\n0fff\n0fff\n0fff\n").unwrap();
    assert_eq!(held, summary(&cli(p, &out, &[])));
    fs::write(p.join("trace.padlog"), "padlog v1\n0fff\n0000\n0000\n").unwrap();
    assert_ne!(
        held["chain_hash"],
        summary(&cli(p, &out, &[]))["chain_hash"]
    );
}

#[test]
fn short_frame_image_is_distinct_from_map_validation() {
    let projector = FrameProjector::compile(&serde_json::to_vec(&map()).unwrap()).unwrap();
    let error = projector.project_wram(&[]).unwrap_err();
    assert_eq!(error.code, 2);
    assert_eq!(error.message, "invalid frame image");
}

#[cfg(unix)]
#[test]
fn filesystem_operands_preserve_non_unicode_names() {
    use std::os::unix::ffi::OsStringExt;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    bundle(p);
    let rom = p.join(std::ffi::OsString::from_vec(b"synthetic-\xff.bin".to_vec()));
    fs::rename(p.join("cartridge.bin"), &rom).unwrap();
    let out = p.join(std::ffi::OsString::from_vec(b"rows-\xff.jsonl".to_vec()));
    let result = Command::new(env!("CARGO_BIN_EXE_refwork-verify"))
        .args(["frame-export", "--rom"])
        .arg(rom)
        .arg("--map")
        .arg(p.join("map.yaml"))
        .arg("--padlog")
        .arg(p.join("trace.padlog"))
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert_eq!(summary(&result)["frames"], 3);
    assert_eq!(fs::read_to_string(out).unwrap().lines().count(), 3);
}

#[test]
fn staging_directory_cannot_be_the_published_file() {
    let dir = tempfile::tempdir().unwrap();
    bundle(dir.path());
    let out = dir
        .path()
        .join(format!(".frame-export-stage-{}-0", std::process::id()));
    let options = FrameExportOptions {
        rom: dir.path().join("cartridge.bin"),
        map: dir.path().join("map.yaml"),
        padlog: dir.path().join("trace.padlog"),
        out: out.clone(),
        frames: 1,
    };
    export_frames(&options).unwrap();
    assert!(out.is_file());
    assert_eq!(fs::read_to_string(&out).unwrap().lines().count(), 1);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    #[cfg(unix)]
    {
        let linked = FrameExportOptions {
            out: dir.path().join("linked.rows"),
            ..options
        };
        std::os::unix::fs::symlink(
            dir.path().join(format!(
                ".frame-export-stage-{}-1/rows.tmp",
                std::process::id()
            )),
            &linked.out,
        )
        .unwrap();
        assert_eq!(export_frames(&linked).unwrap_err().code, 2);
        assert!(fs::symlink_metadata(&linked.out)
            .unwrap()
            .file_type()
            .is_symlink());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn help_output_failure_is_an_io_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_refwork-verify"))
        .args(["frame-export", "--help"])
        .stdout(fs::File::options().write(true).open("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"frame-export: help I/O error\n");
    let full = fs::File::options().write(true).open("/dev/full").unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_refwork-verify"))
        .args(["frame-export", "--help"])
        .stdout(full.try_clone().unwrap())
        .stderr(full)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn private_staging_remains_usable_with_a_restrictive_umask() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    bundle(p);
    let out = p.join("rows");
    let result = Command::new("sh")
        .args(["-c", r#"umask 0100; exec "$@""#, "sh"])
        .arg(env!("CARGO_BIN_EXE_refwork-verify"))
        .args(["frame-export", "--rom"])
        .arg(p.join("cartridge.bin"))
        .arg("--map")
        .arg(p.join("map.yaml"))
        .arg("--padlog")
        .arg(p.join("trace.padlog"))
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert_eq!(summary(&result)["frames"], 3);
    assert_eq!(fs::read_to_string(out).unwrap().lines().count(), 3);
    assert_eq!(fs::read_dir(p).unwrap().count(), 4);
}
