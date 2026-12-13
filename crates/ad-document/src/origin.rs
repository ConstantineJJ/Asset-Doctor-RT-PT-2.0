//! ADR-0081 (А4): where a primitive and its elements come from in the file.
//!
//! - [`FilePrimitive`]: the glTF `meshes[mesh].primitives[primitive]` of an
//!   AD primitive (`MeshId` is AD's own order).
//! - [`VertexOrigin`] / [`TriangleOrigin`]: what a current vertex or
//!   triangle was in the file — one vertex, several (after a G012 merge), or
//!   unknown. AD keeps no triangle map: a triangle is named by its file
//!   ordinal only while the primitive's triangle list is the file's.
use crate::{AssetDocument, AssetError, AssetResult, DocumentView, ErrorCode, MeshId};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FilePrimitive {
    pub mesh: u32,
    pub primitive: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VertexOrigin {
    /// The file's vertex with this index.
    File(u32),
    /// Several file vertices merged into this one (ascending).
    FileMany(Vec<u32>),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriangleOrigin {
    File(u32),
    Unknown,
}

/// A 64-bit digest of an index list (FNV-1a over u32 words), kept per
/// primitive at load to tell whether the triangles are still the file's.
pub(crate) fn index_digest(indices: &[u32]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &i in indices {
        h = (h ^ u64::from(i)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^ (indices.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

impl AssetDocument {
    /// The file's mesh and primitive for each AD primitive, in `MeshId`
    /// order (set by the GLB import; a document built otherwise has none).
    pub fn with_file_primitives(mut self, primitives: Vec<FilePrimitive>) -> AssetResult<Self> {
        if primitives.len() != self.parts.meshes.len() {
            return Err(AssetError::new(
                ErrorCode::InvalidFormat,
                "File primitive addresses do not match the loaded primitives",
            ));
        }
        self.file_primitives = Some(Arc::from(primitives));
        Ok(self)
    }
    pub fn file_primitive(&self, mesh: MeshId) -> Option<FilePrimitive> {
        self.file_primitives.as_ref()?.get(mesh.0).copied()
    }
}

impl DocumentView<'_> {
    /// What this view's vertex `vertex` of `mesh` was in the file.
    pub fn vertex_origin(&self, mesh: MeshId, vertex: u32) -> VertexOrigin {
        let Some(current) = self.primitives().get(mesh.0) else {
            return VertexOrigin::Unknown;
        };
        if vertex as usize >= current.positions.len() {
            return VertexOrigin::Unknown;
        }
        let source = match self.source_vertices(mesh) {
            None => vertex,
            Some(map) => match map.get(vertex as usize) {
                Some(&s) => s,
                None => return VertexOrigin::Unknown,
            },
        };
        // Merged pairs are [removed, kept] in file vertices; a kept vertex may
        // itself be merged later, so follow the pairs to a fixed point.
        let pairs = self.merged(mesh);
        if pairs.is_empty() {
            return VertexOrigin::File(source);
        }
        let mut members = vec![source];
        let mut grew = true;
        while grew {
            grew = false;
            for &[removed, kept] in pairs {
                if members.contains(&kept) && !members.contains(&removed) {
                    members.push(removed);
                    grew = true;
                }
            }
        }
        if members.len() == 1 {
            VertexOrigin::File(source)
        } else {
            members.sort_unstable();
            VertexOrigin::FileMany(members)
        }
    }
    /// True while this view's triangle list of `mesh` is the file's.
    pub fn triangles_from_file(&self, mesh: MeshId) -> bool {
        self.document()
            .file_index_digests
            .get(mesh.0)
            .is_some_and(|&digest| index_digest(self.indices(mesh)) == digest)
    }
    /// What this view's triangle `ordinal` of `mesh` was in the file.
    pub fn triangle_origin(&self, mesh: MeshId, ordinal: u32) -> TriangleOrigin {
        let count = self.indices(mesh).len() / 3;
        if (ordinal as usize) < count && self.triangles_from_file(mesh) {
            TriangleOrigin::File(ordinal)
        } else {
            TriangleOrigin::Unknown
        }
    }
}
