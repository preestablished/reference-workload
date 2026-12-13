//! Canonical scorer projection and checked, exact frame decoding.
use refwork_featuremap::{CompareOp, FeatureMap, FeatureType, Stability};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use crate::frame_export::ExportError;

#[derive(Debug, Clone, Serialize)]
pub struct FrameProjection {
    pub proj_hash: String,
    pub feat_digest: String,
    pub wram_digest: String,
    pub stable: BTreeMap<String, Value>,
    pub volatile: BTreeMap<String, Value>,
}

struct Guard {
    input: usize,
    op: CompareOp,
    rhs: i128,
}
struct Read {
    name: String,
    stability: Stability,
    kind: FeatureType,
    start: usize,
    end: usize,
    guard: Option<Guard>,
}

/// A runtime map compiled once; raw stable slices retain authored order.
pub struct FrameProjector {
    reads: Vec<Read>,
    layout: [u8; 32],
    guards: BTreeSet<usize>,
}

fn invalid() -> ExportError {
    ExportError::input("invalid feature map")
}
fn string(hasher: &mut blake3::Hasher, value: &str) -> Result<(), ExportError> {
    hasher.update(
        &u32::try_from(value.len())
            .map_err(|_| invalid())?
            .to_le_bytes(),
    );
    hasher.update(value.as_bytes());
    Ok(())
}

impl FrameProjector {
    /// Validate original YAML integers before the shared parser's integer casts.
    pub fn compile(yaml: &[u8]) -> Result<Self, ExportError> {
        let raw: serde_yaml::Value = serde_yaml::from_slice(yaml).map_err(|_| invalid())?;
        if let Some(features) = raw.get("features").and_then(|v| v.as_sequence()) {
            for feature in features {
                for value in [
                    feature.get("offset"),
                    feature.get("valid_when").and_then(|g| g.get("value")),
                ]
                .into_iter()
                .flatten()
                {
                    let valid = value.as_i64().is_some()
                        || value
                            .as_str()
                            .and_then(|s| s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")))
                            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
                            .and_then(|s| i64::from_str_radix(s, 16).ok())
                            .is_some();
                    if !valid {
                        return Err(invalid());
                    }
                }
            }
        }
        let text = std::str::from_utf8(yaml).map_err(|_| invalid())?;
        let (map, errors) = refwork_featuremap::parse_feature_map(text).map_err(|_| invalid())?;
        if !errors.is_empty() {
            return Err(invalid());
        }
        Self::from_map(map)
    }

    fn from_map(map: FeatureMap) -> Result<Self, ExportError> {
        let mut h = blake3::Hasher::new();
        h.update(b"determinism.state-scorer.stable-layout.v1");
        let mut regions = BTreeMap::new();
        for region in &map.regions {
            if regions.insert(region.name.clone(), region.size).is_some() {
                return Err(invalid());
            }
            string(&mut h, &region.name)?;
            h.update(&region.size.to_le_bytes());
        }
        let names: BTreeMap<_, _> = map
            .features
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.clone(), i))
            .collect();
        if names.len() != map.features.len() {
            return Err(invalid());
        }
        let mut guards = BTreeSet::new();
        let mut reads = Vec::new();
        for f in &map.features {
            if f.region != "wram" {
                return Err(invalid());
            }
            let width = f
                .feature_type
                .derived_width()
                .or(f.width)
                .ok_or_else(invalid)?;
            if width == 0
                || width > u16::MAX as u32
                || f.feature_type
                    .derived_width()
                    .is_some_and(|w| f.width.is_some_and(|v| v != w))
            {
                return Err(invalid());
            }
            let start = usize::try_from(f.offset.0).map_err(|_| invalid())?;
            let end = start.checked_add(width as usize).ok_or_else(invalid)?;
            if end > 0x20000 || end as u64 > *regions.get(&f.region).ok_or_else(invalid)? {
                return Err(invalid());
            }
            let guard = if let Some(g) = &f.valid_when {
                let index = *names.get(&g.feature).ok_or_else(invalid)?;
                let reference = &map.features[index];
                if reference.stability != Stability::Stable
                    || reference.feature_type == FeatureType::Bytes
                {
                    return Err(invalid());
                }
                guards.insert(index);
                Some(Guard {
                    input: index,
                    op: g.op.clone(),
                    rhs: i128::from(g.value.0),
                })
            } else {
                None
            };
            if f.stability == Stability::Stable {
                string(&mut h, &f.name)?;
                string(&mut h, &f.region)?;
                h.update(&(start as u64).to_le_bytes());
                let kind = serde_json::to_value(&f.feature_type).map_err(|_| invalid())?;
                string(&mut h, kind.as_str().ok_or_else(invalid)?)?;
                if f.feature_type == FeatureType::Bytes {
                    h.update(&(width as u16).to_le_bytes());
                }
            }
            reads.push(Read {
                name: f.name.clone(),
                stability: f.stability.clone(),
                kind: f.feature_type.clone(),
                start,
                end,
                guard,
            });
        }
        Ok(Self {
            reads,
            layout: *h.finalize().as_bytes(),
            guards,
        })
    }

    pub fn layout_hash(&self) -> String {
        blake3::Hash::from(self.layout).to_hex().to_string()
    }
    pub fn projection_id(&self) -> String {
        format!(
            "determinism.state-scorer.canonical.v1:{}",
            self.layout_hash()
        )
    }

    pub fn project_wram(&self, wram: &[u8]) -> Result<FrameProjection, ExportError> {
        let mut canonical = blake3::Hasher::new();
        canonical.update(b"determinism.state-scorer.canonical.v1");
        canonical.update(&self.layout);
        let mut decoded = BTreeMap::new();
        for &i in &self.guards {
            decoded.insert(i, self.decode(i, wram)?);
        }
        let mut stable = BTreeMap::new();
        let mut volatile = BTreeMap::new();
        for (i, r) in self.reads.iter().enumerate() {
            let bytes = wram
                .get(r.start..r.end)
                .ok_or_else(|| ExportError::input("invalid frame image"))?;
            if r.stability == Stability::Stable {
                canonical.update(bytes);
            }
            let valid = match &r.guard {
                Some(guard) => {
                    let v = &decoded[&guard.input];
                    let n = v
                        .as_i64()
                        .map(i128::from)
                        .or_else(|| v.as_u64().map(i128::from))
                        .ok_or_else(invalid)?;
                    let rhs = guard.rhs;
                    match guard.op {
                        CompareOp::Eq => n == rhs,
                        CompareOp::Ne => n != rhs,
                        CompareOp::Lt => n < rhs,
                        CompareOp::Le => n <= rhs,
                        CompareOp::Gt => n > rhs,
                        CompareOp::Ge => n >= rhs,
                    }
                }
                None => true,
            };
            let value = if !valid {
                Value::Null
            } else if let Some(v) = decoded.get(&i) {
                v.clone()
            } else {
                self.decode(i, wram)?
            };
            if r.stability == Stability::Stable {
                stable.insert(r.name.clone(), value);
            } else {
                volatile.insert(r.name.clone(), value);
            }
        }
        #[derive(Serialize)]
        struct Features<'a> {
            stable: &'a BTreeMap<String, Value>,
            volatile: &'a BTreeMap<String, Value>,
        }
        let mut features = blake3::Hasher::new();
        features.update(b"refwork.frame-export.features.v1");
        features.update(
            &serde_json::to_vec(&Features {
                stable: &stable,
                volatile: &volatile,
            })
            .map_err(|_| invalid())?,
        );
        Ok(FrameProjection {
            proj_hash: canonical.finalize().to_hex().to_string(),
            feat_digest: features.finalize().to_hex().to_string(),
            wram_digest: blake3::hash(wram).to_hex().to_string(),
            stable,
            volatile,
        })
    }

    fn decode(&self, index: usize, wram: &[u8]) -> Result<Value, ExportError> {
        let r = &self.reads[index];
        let b = wram
            .get(r.start..r.end)
            .ok_or_else(|| ExportError::input("invalid frame image"))?;
        use FeatureType::*;
        let unsigned = |big: bool| -> u64 {
            if big {
                b.iter().fold(0, |n, v| (n << 8) | u64::from(*v))
            } else {
                b.iter().rev().fold(0, |n, v| (n << 8) | u64::from(*v))
            }
        };
        let bcd = || -> Result<Value, ExportError> {
            let mut n = 0u64;
            for v in b.iter().rev() {
                if v >> 4 > 9 || v & 15 > 9 {
                    return Err(ExportError {
                        code: 1,
                        message: format!("decode error for feature {}", r.name),
                    });
                }
                n = n * 100 + u64::from(v >> 4) * 10 + u64::from(v & 15);
            }
            Ok(n.into())
        };
        Ok(match r.kind {
            U8 | U16le | U32le | Bitflags8 | Bitflags16le | Bitflags32le => unsigned(false).into(),
            U16be | U32be => unsigned(true).into(),
            I8 | I16le | I32le | I16be | I32be => {
                let n = unsigned(matches!(r.kind, I16be | I32be));
                let shift = 64 - b.len() * 8;
                (((n << shift) as i64) >> shift).into()
            }
            Bcd8 | Bcd16le => bcd()?,
            Bytes => Value::String(format!("blake3:{}", blake3::hash(b).to_hex())),
        })
    }
}
