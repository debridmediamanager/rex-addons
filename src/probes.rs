//! The probes this host made of an addon's titles, by title id: what `probes.json` holds. A
//! library of tens of thousands of titles makes it over 100 MB, so it is written only after a
//! change.
use std::io::Write;
use std::path::Path;

use serde_json::{Map, Value as Json};

#[derive(Default)]
pub struct Probes {
    by_id: Map<String, Json>,
    /// Changed since it was read or last written.
    changed: bool,
}

impl Probes {
    /// The file's probes; none where it is missing or damaged.
    pub fn read(path: &Path) -> Probes {
        let by_id = match crate::addons::read_json(path) {
            Some(Json::Object(by_id)) => by_id,
            _ => Map::new(),
        };
        Probes { by_id, changed: false }
    }

    pub fn get(&self, id: &str) -> Option<Json> {
        self.by_id.get(id).cloned()
    }

    pub fn insert(&mut self, id: String, probe: &Json) {
        self.by_id.insert(id, probe.clone());
        self.changed = true;
    }

    pub fn remove(&mut self, id: &str) {
        self.changed |= self.by_id.remove(id).is_some();
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        let before = self.by_id.len();
        self.by_id.retain(|id, _| keep(id));
        self.changed |= self.by_id.len() != before;
    }

    /// Writes the file if a probe changed. A write that fails is due again the next time.
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        if !self.changed {
            return Ok(());
        }
        let tmp = path.with_extension("tmp");
        let mut file = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        serde_json::to_writer(&mut file, &self.by_id)?;
        file.flush()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        self.changed = false;
        Ok(())
    }
}
