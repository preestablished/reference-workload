#[path = "support/projection_cases.rs"]
mod projection_cases;
use refwork_verify::FrameProjector;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
const REV: &str = "64b9084d7bc6628651a2cc15cc0852d130e41f78";
fn check(results: &[Value]) {
    for (c, r) in projection_cases::cases().iter().zip(results) {
        assert_eq!(c["name"], r["name"]);
        let projector = FrameProjector::compile(c["yaml"].as_str().unwrap().as_bytes());
        if !c["valid"].as_bool().unwrap() {
            if c.get("layout_only").is_none() {
                assert!(projector.is_err(), "{}", c["name"]);
            }
            assert_eq!(r["rejected"], true);
            continue;
        }
        let p = projector.unwrap();
        let wram: Vec<_> = c["wram"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u8)
            .collect();
        assert_eq!(p.layout_hash(), r["layout"]);
        assert_eq!(p.project_wram(&wram).unwrap().proj_hash, r["canonical"]);
    }
}
#[test]
fn literal_canonical_vectors() {
    let results: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/canonical-projection/golden.json")).unwrap();
    assert_eq!(results.len(), projection_cases::cases().len());
    check(&results);
}
#[test]
#[ignore = "requires the pinned read-only scorer source checkout"]
fn differential_against_pinned_scorer() {
    let repo =
        PathBuf::from(std::env::var_os("STATE_SCORER_REPO").expect("STATE_SCORER_REPO required"))
            .canonicalize()
            .unwrap();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8(o.stdout).unwrap()
    };
    assert_eq!(git(&["rev-parse", "HEAD"]).trim(), REV);
    assert!(
        git(&[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--",
            "Cargo.toml",
            "Cargo.lock",
            "crates/scorer-features",
            "crates/scorer-novelty",
            "crates/scorer-dsl"
        ])
        .trim()
        .is_empty(),
        "dirty oracle inventory"
    );
    let scratch = tempfile::tempdir().unwrap();
    fs::create_dir(scratch.path().join("src")).unwrap();
    let features = repo.join("crates/scorer-features");
    let novelty = repo.join("crates/scorer-novelty");
    let manifest=format!("[package]\nname=\"canonical-oracle\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n[dependencies]\nscorer-features={{path={:?}}}\nscorer-novelty={{path={:?}}}\nserde_json=\"=1.0.150\"\n",features,novelty);
    fs::write(scratch.path().join("Cargo.toml"), manifest).unwrap();
    fs::write(
        scratch.path().join("src/main.rs"),
        include_str!("fixtures/canonical-projection/oracle.rs"),
    )
    .unwrap();
    let mut child = Command::new("cargo")
        .args(["run", "--quiet", "--manifest-path"])
        .arg(scratch.path().join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", scratch.path().join("target"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start standalone oracle");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&projection_cases::cases()).unwrap())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "oracle build/run failed (check cached dependencies for offline mode)"
    );
    let results: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    check(&results);
    if let Some(evidence) = std::env::var_os("CANONICAL_ORACLE_EVIDENCE") {
        let evidence = PathBuf::from(evidence);
        fs::create_dir_all(&evidence).unwrap();
        for file in ["Cargo.lock", "Cargo.toml", "src/main.rs"] {
            fs::copy(
                scratch.path().join(file),
                evidence.join(file.replace('/', "_")),
            )
            .unwrap();
        }
        fs::write(evidence.join("output.json"), out.stdout).unwrap();
        fs::write(evidence.join("revision.txt"), REV).unwrap();
    }
    let golden: Value =
        serde_json::from_str(include_str!("fixtures/canonical-projection/golden.json")).unwrap();
    assert_eq!(serde_json::to_value(&results).unwrap(), golden);
}
