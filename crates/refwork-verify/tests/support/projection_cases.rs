use serde_json::{json, Value};

/// All coordinates below are generated synthetic vector positions.
pub fn cases() -> Vec<Value> {
    let kinds = [
        ("u8", vec![255]),
        ("u16le", vec![1, 128]),
        ("u16be", vec![128, 1]),
        ("u32le", vec![1, 0, 0, 128]),
        ("u32be", vec![128, 0, 0, 1]),
        ("i8", vec![128]),
        ("i16le", vec![0, 128]),
        ("i16be", vec![128, 0]),
        ("i32le", vec![0, 0, 0, 128]),
        ("i32be", vec![128, 0, 0, 0]),
        ("bitflags8", vec![129]),
        ("bitflags16le", vec![1, 128]),
        ("bitflags32le", vec![1, 0, 0, 128]),
        ("bcd8", vec![0x42]),
        ("bcd16le", vec![0x34, 0x12]),
        ("bytes", vec![1, 2, 3, 4]),
    ];
    let mut wram = vec![0u8; 256];
    let mut features = Vec::new();
    let mut cursor = 8;
    for (i, (kind, bytes)) in kinds.iter().enumerate() {
        let mut f = json!({"name":format!("field_{i}"),"region":"wram","offset":cursor,"type":kind,"semantics":"opaque","stability":"stable"});
        if *kind == "bytes" {
            f["width"] = json!(bytes.len());
        }
        wram[cursor..cursor + bytes.len()].copy_from_slice(bytes);
        features.push(f);
        cursor += bytes.len() + 1;
    }
    features.push(json!({"name":"tick","region":"wram","offset":cursor,"type":"u8","semantics":"counter","stability":"volatile"}));
    features.push(json!({"name":"masked","region":"wram","offset":cursor+1,"type":"u8","semantics":"opaque","stability":"stable","valid_when":{"feature":"field_0","op":"eq","value":0}}));
    let map = json!({"schema_version":1,"kind":"feature-map","meta":{"name":"synthetic-projection","workload":"synthetic","game_revision":"synthetic","version":1},"regions":[{"name":"wram","size":256},{"name":"unused","size":16}],"features":features});
    let layout = json!([{"region":"wram","offset":0,"len":256}]);
    let make = |name: &str, map: Value, wram: Vec<u8>, layout: Value| json!({"name":name,"yaml":serde_json::to_string(&map).unwrap(),"wram":wram,"layout":layout,"valid":true});
    let mut cases = vec![make("base", map.clone(), wram.clone(), layout.clone())];
    let mut m = map.clone();
    m["features"].as_array_mut().unwrap().reverse();
    cases.push(make("feature_order", m, wram.clone(), layout.clone()));
    let mut m = map.clone();
    m["regions"].as_array_mut().unwrap().reverse();
    cases.push(make("region_order", m, wram.clone(), layout.clone()));
    let mut w = wram.clone();
    w[cursor] = 7;
    cases.push(make("volatile_change", map.clone(), w, layout.clone()));
    let mut w = wram.clone();
    w[cursor + 1] = 7;
    cases.push(make("masked_stable_change", map.clone(), w, layout.clone()));
    let mut m = map.clone();
    m["meta"]["version"] = json!(2);
    m["features"][0]["discretize"] = json!({"kind":"bucket","size":4});
    cases.push(make("metadata_bins", m, wram.clone(), layout.clone()));
    cases.push(make(
        "packing_order",
        map.clone(),
        wram.clone(),
        json!([{"region":"wram","offset":128,"len":128},{"region":"wram","offset":0,"len":128}]),
    ));
    let mut m = map.clone();
    m["regions"].as_array_mut().unwrap().pop();
    cases.push(make("unused_region", m, wram.clone(), layout.clone()));
    let mut m = map.clone();
    m["features"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["name"] == "masked")
        .unwrap()["valid_when"]["value"] = json!(i64::MIN);
    cases.push(make(
        "signed_guard_boundary",
        m,
        wram.clone(),
        layout.clone(),
    ));
    // Shared rejection cases; never hash an oracle map that failed compilation.
    let mut m = map.clone();
    m["regions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"wram","size":256}));
    let mut c = make("duplicate_region", m, wram.clone(), layout.clone());
    c["valid"] = json!(false);
    cases.push(c);
    for (name, literal) in [
        ("guard_overflow", "9223372036854775808"),
        ("guard_max", "18446744073709551615"),
        ("guard_hex", "\"0x8000000000000000\""),
    ] {
        let mut m = map.clone();
        m["features"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f["name"] == "masked")
            .unwrap()["valid_when"]["value"] = serde_json::from_str(literal).unwrap();
        let text = serde_json::to_string(&m).unwrap();
        cases.push(json!({"name":name,"yaml":text,"wram":wram,"layout":layout,"valid":false}));
    }
    for (name, bad) in [
        ("empty_layout", json!([])),
        (
            "overlap_layout",
            json!([{"region":"wram","offset":0,"len":256},{"region":"wram","offset":0,"len":1}]),
        ),
        (
            "uncovered_layout",
            json!([{"region":"wram","offset":0,"len":1}]),
        ),
    ] {
        let mut c = make(name, map.clone(), wram.clone(), bad);
        c["valid"] = json!(false);
        c["layout_only"] = json!(true);
        cases.push(c);
    }
    cases
}
