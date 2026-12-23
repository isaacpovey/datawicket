use std::sync::Arc;

use datawicket_core::{connection::EngineId, engine::Engine};

/// The database types this app knows, in the order they are offered.
#[derive(Clone)]
pub struct EngineRegistry {
    engines: Arc<[Arc<dyn Engine>]>,
}

impl EngineRegistry {
    pub fn new(engines: Vec<Arc<dyn Engine>>) -> Self {
        Self {
            engines: engines.into_iter().collect(),
        }
    }

    pub fn engines(&self) -> &[Arc<dyn Engine>] {
        &self.engines
    }

    pub fn find(&self, id: &EngineId) -> Option<&Arc<dyn Engine>> {
        self.engines
            .iter()
            .find(|engine| engine.descriptor().id == *id)
    }
}
