use std::sync::Arc;

use cad_kernel_occt::OcctShape;
use cad_types::DocId;
use dashmap::DashMap;
use tokio::sync::Mutex;

/// Single CAD document state held in memory during the M0 vertical spike.
#[derive(Debug)]
pub struct SpikeDocEntry {
    pub shape: OcctShape,
    pub dx: f64,
    pub dy: f64,
    pub dz: f64,
    pub fillet_radius: f64,
}

/// Thread-safe multi-document registry isolating CAD geometry per `DocId`.
#[derive(Debug, Clone, Default)]
pub struct SpikeDocRegistry {
    docs: Arc<DashMap<DocId, Arc<Mutex<SpikeDocEntry>>>>,
}

impl SpikeDocRegistry {
    /// Creates an empty multi-document registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces `doc_id` with `entry` and returns its per-document mutex.
    pub fn upsert(&self, doc_id: DocId, entry: SpikeDocEntry) -> Arc<Mutex<SpikeDocEntry>> {
        let handle = Arc::new(Mutex::new(entry));
        self.docs.insert(doc_id, Arc::clone(&handle));
        handle
    }

    /// Returns the per-document mutex handle for `doc_id` if present.
    pub fn get(&self, doc_id: &DocId) -> Option<Arc<Mutex<SpikeDocEntry>>> {
        self.docs.get(doc_id).map(|entry| Arc::clone(entry.value()))
    }

    /// Lists all active document IDs in deterministic sorted order.
    pub fn list_doc_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .docs
            .iter()
            .map(|entry| entry.key().0.clone())
            .collect();
        ids.sort();
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn registry_isolates_and_sorts_documents() {
        let registry = SpikeDocRegistry::new();
        assert!(registry.list_doc_ids().is_empty());

        let doc_b = DocId("doc-b".to_owned());
        let doc_a = DocId("doc-a".to_owned());

        let shape_a = OcctShape::make_box(10.0, 10.0, 10.0).unwrap();
        let shape_b = OcctShape::make_box(20.0, 20.0, 20.0).unwrap();

        registry.upsert(
            doc_b.clone(),
            SpikeDocEntry {
                shape: shape_b,
                dx: 20.0,
                dy: 20.0,
                dz: 20.0,
                fillet_radius: 2.0,
            },
        );
        registry.upsert(
            doc_a.clone(),
            SpikeDocEntry {
                shape: shape_a,
                dx: 10.0,
                dy: 10.0,
                dz: 10.0,
                fillet_radius: 1.0,
            },
        );

        assert_eq!(registry.list_doc_ids(), vec!["doc-a", "doc-b"]);

        let guard_a = registry.get(&doc_a).unwrap().lock_owned().await;
        let guard_b = registry.get(&doc_b).unwrap().lock_owned().await;
        assert_eq!(guard_a.dx, 10.0);
        assert_eq!(guard_b.dx, 20.0);
        assert!(registry.get(&DocId("missing".to_owned())).is_none());
    }
}
