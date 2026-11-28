//! ADR-0068 Multi Compare: up to ten read-only models in fixed coloured
//! slots. Models here are never edited, saved or given a history; the Basic
//! model may sit in a slot too, but it stays owned by Basic.
use crate::imports::PreparedAsset;
use crate::worker::{Request, Worker};
use ad_document::{AssetResult, geometry_bytes};
use std::{collections::VecDeque, path::PathBuf};

pub const SLOTS: usize = 10;
/// Owner 2026-11-28: every slot keeps its own muted colour.
pub const SLOT_COLORS: [[u8; 3]; SLOTS] = [
    [92, 128, 170],  // steel blue
    [150, 108, 165], // mauve
    [96, 150, 112],  // sage
    [176, 128, 86],  // tan
    [84, 146, 156],  // teal
    [170, 98, 112],  // dusty rose
    [138, 138, 88],  // olive
    [112, 112, 176], // periwinkle
    [168, 146, 104], // sand
    [86, 140, 132],  // slate green
];
/// Starting CPU budget of all Compare models together (ADR-0068 §2), to be
/// tuned after measuring the owner's models.
pub const CPU_BUDGET: u64 = 16 << 30;
/// Compare documents get ids far above Basic import tickets, so a Compare
/// model never shares a document id (picking, Work-Tree, GPU scene tag)
/// with a Basic one.
const ID_BASE: u64 = 1 << 40;

/// Where a slot's model lives.
pub enum Holder {
    /// The Basic model (owned by Basic, shown read-only here).
    Basic,
    /// A Compare model; None while it is the shown model.
    Loaded(Option<Box<PreparedAsset>>),
}

pub struct Entry {
    pub name: String,
    /// Accounted CPU bytes (0 for the Basic model: Basic owns it).
    pub bytes: u64,
    pub holder: Holder,
}

pub struct Compare {
    pub slots: Vec<Option<Entry>>,
    pub shown: Option<usize>,
    pending: VecDeque<PathBuf>,
    loading: Option<PathBuf>,
    imports: Worker<PathBuf, PreparedAsset>,
}

/// What one poll of the import queue produced.
pub enum Polled {
    Added(usize),
    Refused(String),
}

fn prepare(request: &Request<PathBuf>) -> AssetResult<PreparedAsset> {
    crate::imports::prepare_with_id(request, ad_document::DocumentId(ID_BASE + request.ticket))
}

/// CPU bytes a model keeps while it sits in a slot: the source file, the
/// decoded geometry and its snapshot, and the decoded textures with mips.
pub fn accounted_bytes(asset: &PreparedAsset) -> u64 {
    let snapshot = asset.snapshot();
    let geometry =
        geometry_bytes(snapshot.positions.len(), snapshot.indices.len()).unwrap_or(usize::MAX);
    let textures = asset.document().texture_stats();
    [
        asset.document().source().len(),
        geometry,
        geometry,
        textures.rgba_bytes,
        textures.mip_bytes,
    ]
    .iter()
    .fold(0u64, |sum, &b| sum.saturating_add(b as u64))
}

impl Compare {
    pub fn new() -> Self {
        Self {
            slots: (0..SLOTS).map(|_| None).collect(),
            shown: None,
            pending: VecDeque::new(),
            loading: None,
            imports: Worker::new(prepare, "Importer could not safely decode this model"),
        }
    }
    pub fn count(&self) -> usize {
        self.slots.iter().flatten().count()
    }
    pub fn is_loading(&self) -> bool {
        self.loading.is_some() || !self.pending.is_empty()
    }
    pub fn queued(&self) -> usize {
        self.pending.len() + usize::from(self.loading.is_some())
    }
    pub fn total_bytes(&self) -> u64 {
        self.slots.iter().flatten().map(|e| e.bytes).sum()
    }
    pub fn basic_slot(&self) -> Option<usize> {
        self.slots.iter().position(|e| {
            e.as_ref()
                .is_some_and(|e| matches!(e.holder, Holder::Basic))
        })
    }
    /// Puts the Basic model in the first free slot (if it is not in one).
    pub fn place_basic(&mut self, name: &str) -> Option<usize> {
        if let Some(slot) = self.basic_slot() {
            if let Some(entry) = self.slots[slot].as_mut() {
                entry.name = name.to_owned();
            }
            return Some(slot);
        }
        let slot = self.slots.iter().position(Option::is_none)?;
        self.slots[slot] = Some(Entry {
            name: name.to_owned(),
            bytes: 0,
            holder: Holder::Basic,
        });
        Some(slot)
    }
    /// Queues files for the free slots; returns the names refused because
    /// all ten slots (with the files already queued) are taken.
    pub fn enqueue(&mut self, paths: Vec<PathBuf>) -> Vec<String> {
        let mut refused = Vec::new();
        for path in paths {
            if self.count() + self.queued() >= SLOTS {
                refused.push(file_name(&path));
            } else {
                self.pending.push_back(path);
            }
        }
        refused
    }
    /// Cancels the import in flight and the queue.
    pub fn cancel(&mut self) {
        self.imports.cancel();
        self.pending.clear();
        self.loading = None;
    }
    /// Starts the next queued import and collects a finished one.
    pub fn poll(&mut self) -> Option<Polled> {
        if self.loading.is_none()
            && let Some(path) = self.pending.pop_front()
        {
            eprintln!("compare_import_started name={}", file_name(&path));
            self.imports.request(path.clone());
            self.loading = Some(path);
        }
        let completion = self.imports.poll()?;
        if completion.ticket != self.imports.ticket() {
            return None;
        }
        let path = self.loading.take()?;
        let name = file_name(&path);
        Some(match completion.result {
            Err(error) => Polled::Refused(format!("{name}: {error}")),
            Ok(asset) => self.admit(name, asset),
        })
    }
    /// ADR-0068 §2: a model is kept only if all Compare models together stay
    /// within the CPU budget and a slot is free.
    fn admit(&mut self, name: String, asset: PreparedAsset) -> Polled {
        let bytes = accounted_bytes(&asset);
        if self.total_bytes().saturating_add(bytes) > CPU_BUDGET {
            return Polled::Refused(format!(
                "{name}: не хватит памяти сравнения ({} МБ из {} МБ уже занято); уберите модель",
                bytes >> 20,
                self.total_bytes() >> 20
            ));
        }
        let Some(slot) = self.slots.iter().position(Option::is_none) else {
            return Polled::Refused(format!("{name}: все 10 мест заняты"));
        };
        eprintln!(
            "compare_model_added slot={slot} document={} bytes={bytes} total={}",
            asset.document().id().0,
            self.total_bytes() + bytes
        );
        self.slots[slot] = Some(Entry {
            name,
            bytes,
            holder: Holder::Loaded(Some(Box::new(asset))),
        });
        Polled::Added(slot)
    }
    /// Removes a Compare model (never the Basic one). The shown model must
    /// be given back first.
    pub fn remove(&mut self, slot: usize) -> bool {
        let removable = self
            .slots
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|e| matches!(e.holder, Holder::Loaded(Some(_))));
        if removable {
            self.slots[slot] = None;
            if self.shown == Some(slot) {
                self.shown = None;
            }
        }
        removable
    }
    /// Takes a Compare model out of its slot to show it.
    pub fn take(&mut self, slot: usize) -> Option<PreparedAsset> {
        match self.slots.get_mut(slot)?.as_mut()?.holder {
            Holder::Loaded(ref mut asset) => asset.take().map(|a| *a),
            Holder::Basic => None,
        }
    }
    /// Gives a shown Compare model back to its slot.
    pub fn give_back(&mut self, slot: usize, asset: PreparedAsset) {
        if let Some(Some(Entry {
            holder: Holder::Loaded(held),
            ..
        })) = self.slots.get_mut(slot)
            && held.is_none()
        {
            *held = Some(Box::new(asset));
        }
    }
}

pub fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(128)
        .collect()
}

/// What the interface shows of Compare (built each frame).
#[derive(Clone, Default)]
pub struct View {
    pub slots: Vec<Option<SlotView>>,
    pub shown: Option<usize>,
    pub queued: usize,
}
#[derive(Clone)]
pub struct SlotView {
    pub name: String,
    pub basic: bool,
}

impl Compare {
    pub fn view(&self) -> View {
        View {
            slots: self
                .slots
                .iter()
                .map(|e| {
                    e.as_ref().map(|e| SlotView {
                        name: e.name.clone(),
                        basic: matches!(e.holder, Holder::Basic),
                    })
                })
                .collect(),
            shown: self.shown,
            queued: self.queued(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/fixtures/{name}"))
    }
    fn wait(compare: &mut Compare) -> Polled {
        let started = std::time::Instant::now();
        loop {
            if let Some(polled) = compare.poll() {
                return polled;
            }
            assert!(started.elapsed().as_secs() < 30, "import timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn colours_are_unique() {
        for (i, a) in SLOT_COLORS.iter().enumerate() {
            assert!(SLOT_COLORS[i + 1..].iter().all(|b| a != b));
        }
    }

    #[test]
    fn queue_fills_free_slots_and_refuses_the_eleventh() {
        let mut compare = Compare::new();
        assert_eq!(compare.place_basic("Basic.glb"), Some(0));
        // The Basic model keeps its slot and is not counted twice.
        assert_eq!(compare.place_basic("Renamed.glb"), Some(0));
        let refused = compare.enqueue((0..10).map(|_| fixture("Twin_Cubes.glb")).collect());
        assert_eq!(refused.len(), 1, "nine free slots for ten files");
        let Polled::Added(slot) = wait(&mut compare) else {
            panic!("fixture refused");
        };
        assert_eq!(slot, 1);
        compare.cancel();
        assert!(!compare.is_loading());
        // Ids never collide with Basic import tickets.
        let asset = compare.take(1).unwrap();
        assert!(asset.document().id().0 > ID_BASE);
        assert!(accounted_bytes(&asset) > 0);
        assert_eq!(compare.total_bytes(), accounted_bytes(&asset));
        compare.give_back(1, asset);
        // The Basic slot cannot be removed or taken; a Compare one can.
        assert!(compare.take(0).is_none());
        assert!(!compare.remove(0));
        assert!(compare.remove(1));
        assert_eq!(compare.total_bytes(), 0);
        assert_eq!(compare.count(), 1);
    }

    #[test]
    fn a_broken_file_is_refused_and_nothing_is_added() {
        let mut compare = Compare::new();
        compare.enqueue(vec![fixture("Bad_Truncated.glb")]);
        assert!(matches!(wait(&mut compare), Polled::Refused(_)));
        assert_eq!(compare.count(), 0);
        assert!(!compare.is_loading());
    }
}
