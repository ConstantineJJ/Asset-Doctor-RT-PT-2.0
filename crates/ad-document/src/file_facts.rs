//! ADR-0077 (F5): what the opened glTF file holds, for «Инфо»: accessors
//! (and how many were sparse), extensions, alpha modes and morph targets by
//! mesh. Read once at import; edits do not change it.
use crate::AssetDocument;
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileFacts {
    pub accessors: usize,
    pub sparse_accessors: usize,
    pub extensions_used: Vec<String>,
    /// As the file lists them (also those the viewer may leave out).
    pub extensions_required: Vec<String>,
    pub materials: usize,
    pub alpha_opaque: usize,
    pub alpha_mask: usize,
    pub alpha_blend: usize,
    /// Per glTF mesh with morph targets: its name and its targets' names
    /// (`extras.targetNames`, else «Цель N»).
    pub morph_meshes: Vec<(String, Vec<String>)>,
}

impl AssetDocument {
    pub fn with_file_facts(mut self, facts: FileFacts) -> Self {
        self.file_facts = Some(Arc::new(facts));
        self
    }
    pub fn file_facts(&self) -> Option<&FileFacts> {
        self.file_facts.as_deref()
    }
}
