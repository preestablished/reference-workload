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
        let mut command = Command::new("git");
        for (key, _) in
            std::env::vars_os().filter(|(key, _)| key.as_encoded_bytes().starts_with(b"GIT_"))
        {
            command.env_remove(key);
        }
        let o = command
            .args(["-c", "core.fsmonitor=false"])
            .arg("--no-optional-locks")
            .arg("--no-replace-objects")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8(o.stdout).unwrap()
    };
    assert_eq!(
        PathBuf::from(git(&["rev-parse", "--show-toplevel"]).trim())
            .canonicalize()
            .unwrap(),
        repo
    );
    assert_eq!(git(&["rev-parse", "HEAD"]).trim(), REV);
    assert!(
        git(&[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored=matching",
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
    let inventory = git(&[
        "ls-files",
        "-v",
        "--",
        "Cargo.toml",
        "Cargo.lock",
        "crates/scorer-features",
        "crates/scorer-novelty",
        "crates/scorer-dsl",
    ]);
    assert!(
        inventory.lines().all(|line| line.starts_with("H ")),
        "oracle inventory has hidden index flags"
    );
    // Compare material source bytes with the pinned tree, independent of index/stat caches.
    let tree = git(&[
        "ls-tree",
        "-r",
        "-z",
        REV,
        "--",
        "Cargo.toml",
        "Cargo.lock",
        "crates/scorer-features",
        "crates/scorer-novelty",
        "crates/scorer-dsl",
    ]);
    let verify_contents = || {
        for entry in tree.split('\0').filter(|entry| !entry.is_empty()) {
            let (object, path) = entry.split_once('\t').unwrap();
            let expected = object.split_whitespace().nth(2).unwrap();
            assert_eq!(
                git(&["hash-object", "--no-filters", "--", path]).trim(),
                expected,
                "oracle source differs from pinned tree"
            );
        }
    };
    verify_contents();
    let evidence = std::env::var_os("CANONICAL_ORACLE_EVIDENCE").map(|path| {
        let path = PathBuf::from(path);
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."))
            .canonicalize()
            .unwrap();
        assert!(
            !parent.starts_with(&repo),
            "evidence must be outside oracle checkout"
        );
        let path = parent.join(path.file_name().expect("evidence directory name required"));
        // A fresh directory rejects existing symlink/hard-link destinations before any write.
        fs::create_dir(&path).expect("evidence directory must be new");
        path
    });
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let scratch_parent = std::env::temp_dir().canonicalize().unwrap();
    assert!(
        !scratch_parent.starts_with(&repo) && !scratch_parent.starts_with(&workspace),
        "scratch must be outside both checkouts"
    );
    let scratch = tempfile::tempdir_in(scratch_parent).unwrap();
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
        .current_dir(scratch.path())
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
    verify_contents();
    if let Some(evidence) = evidence {
        let write = |name: &str, bytes: &[u8]| {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(evidence.join(name))
                .unwrap()
                .write_all(bytes)
                .unwrap();
        };
        for file in ["Cargo.lock", "Cargo.toml", "src/main.rs"] {
            write(
                &file.replace('/', "_"),
                &fs::read(scratch.path().join(file)).unwrap(),
            );
        }
        write("output.json", &out.stdout);
        write("revision.txt", REV.as_bytes());
    }
    let results: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    check(&results);
    let golden: Value =
        serde_json::from_str(include_str!("fixtures/canonical-projection/golden.json")).unwrap();
    assert_eq!(serde_json::to_value(&results).unwrap(), golden);
}
