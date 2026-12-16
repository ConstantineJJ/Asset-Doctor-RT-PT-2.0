//! ADR-0079 (А2): a finding's stable identity.
//!
//! - [`SetDigest`]: an order-independent digest of the finding's full
//!   element set, built while the analysis observes every element (the
//!   finding keeps only 16 samples). A reader with the full list computes the
//!   same digest (the mixing is specified below).
//! - [`fingerprint`]: SHA-256 over the rule, its UV set, the primitive's own
//!   content (rest positions, triangle list, and the UV set's values for UV
//!   rules) and the set digest. Edits to other primitives, node moves, skin,
//!   clips and morph weights leave it unchanged; any change to this
//!   primitive's positions or triangles, or to the element set, changes it.
use crate::{Code, DocumentView, Finding, Samples};
use ad_document::sha256::{Sha256, hex};
use ad_document::{AssetError, AssetResult, ErrorCode};

/// SplitMix64's finaliser: spreads one element key over 64 bits.
fn mix(key: u64) -> u64 {
    let mut z = key.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The key of an edge: its lower vertex in the high half.
pub(crate) fn edge_key(pair: [u32; 2]) -> u64 {
    let (a, b) = (pair[0].min(pair[1]), pair[0].max(pair[1]));
    (u64::from(a) << 32) | u64::from(b)
}

/// Multiset digest of element keys: their count, the wrapping sum and the
/// XOR of `mix(key)`. Keys: a vertex or triangle ordinal; an edge
/// `lower << 32 | higher`; a component its smallest vertex.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SetDigest {
    pub count: u64,
    pub sum: u64,
    pub xor: u64,
}

impl SetDigest {
    pub fn add(&mut self, key: u64) {
        let m = mix(key);
        self.count += 1;
        self.sum = self.sum.wrapping_add(m);
        self.xor ^= m;
    }
    pub fn of(keys: impl IntoIterator<Item = u64>) -> Self {
        let mut digest = Self::default();
        for key in keys {
            digest.add(key);
        }
        digest
    }
    /// `ms1-<count>-<sum hex 16><xor hex 16>`.
    pub fn text(&self) -> String {
        format!("ms1-{}-{:016x}{:016x}", self.count, self.sum, self.xor)
    }
}

/// The finding's fingerprint, `sha256:<hex>`, on the view it was found in.
/// Refused when the finding's primitive is not in the view.
pub fn fingerprint(view: &DocumentView, finding: &Finding) -> AssetResult<String> {
    let mesh = view.primitives().get(finding.mesh.0).ok_or_else(|| {
        AssetError::new(
            ErrorCode::InvalidFormat,
            "The finding's primitive is not in this document",
        )
    })?;
    let uv_set = match &finding.samples {
        Samples::Uv { set, .. } | Samples::MissingUv { set } => Some(*set),
        _ => None,
    };
    let mut h = Sha256::new();
    h.update(b"ad.finding/1\0");
    h.update(format!("G{:03}", finding.code as usize + 1).as_bytes());
    h.update(&uv_set.unwrap_or(u32::MAX).to_le_bytes());
    h.update(&(mesh.positions.len() as u64).to_le_bytes());
    for p in &mesh.positions {
        for v in p {
            h.update(&v.to_bits().to_le_bytes());
        }
    }
    let indices = view.indices(finding.mesh);
    h.update(&(indices.len() as u64).to_le_bytes());
    for i in indices {
        h.update(&i.to_le_bytes());
    }
    if matches!(finding.code, Code::ZeroUvArea | Code::OutsideUnitUv)
        && let Some(values) = uv_set.and_then(|set| mesh.source_uv(set))
    {
        h.update(&(values.len() as u64).to_le_bytes());
        for uv in values {
            for v in uv {
                h.update(&v.to_bits().to_le_bytes());
            }
        }
    }
    h.update(&finding.set.count.to_le_bytes());
    h.update(&finding.set.sum.to_le_bytes());
    h.update(&finding.set.xor.to_le_bytes());
    Ok(format!("sha256:{}", hex(&h.finish())))
}

/// ADR-0082 (review A): the same finding (rule, primitive and UV set) with
/// up to `cap` samples, sorted, from a run over that primitive only — for
/// showing every element on the model. `None` when the rule finds nothing
/// there now or could not finish on it (its coverage tells why).
pub fn detail(
    view: &DocumentView,
    finding: &Finding,
    cap: usize,
    cancel: &ad_document::Cancellation,
) -> AssetResult<Option<Finding>> {
    let uv_set = |f: &Finding| match &f.samples {
        Samples::Uv { set, .. } | Samples::MissingUv { set } => Some(*set),
        _ => None,
    };
    let report = crate::analyze_view(
        view,
        crate::Limits {
            samples: cap.max(16),
            only: Some(finding.mesh),
            ..Default::default()
        },
        cancel,
    )?;
    Ok(report
        .findings
        .into_iter()
        .find(|f| f.mesh == finding.mesh && f.code == finding.code && uv_set(f) == uv_set(finding)))
}
