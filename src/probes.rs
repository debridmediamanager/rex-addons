//! The probes this host made of an addon's titles, by title id: what `probes.json` holds. A
//! library of tens of thousands of titles makes it over 100 MB, so it is written only after a
//! change, and each probe is held as its JSON text: parsed, they take nine times the memory.
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use serde_json::value::{to_raw_value, RawValue};
use serde_json::Value as Json;

#[derive(Default)]
pub struct Probes {
    by_id: BTreeMap<String, Box<RawValue>>,
    /// Changed since it was read or last written.
    changed: bool,
}

impl Probes {
    /// The file's probes. A damaged or unreadable file gives none, and is due to be replaced.
    pub fn read(path: &Path) -> Probes {
        let file = match std::fs::read(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Probes::default(),
            file => file.ok(),
        };
        let by_id = file.and_then(|file| serde_json::from_slice(&file).ok());
        Probes { changed: by_id.is_none(), by_id: by_id.unwrap_or_default() }
    }

    pub fn get(&self, id: &str) -> Option<Json> {
        serde_json::from_str(self.by_id.get(id)?.get()).ok()
    }

    pub fn insert(&mut self, id: String, probe: &Json) {
        self.by_id.insert(id, to_raw_value(probe).unwrap());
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

#[cfg(test)]
mod tests {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use super::*;

    thread_local!(static HELD: Cell<isize> = const { Cell::new(0) });

    /// Counts what each thread's allocations hold.
    struct Counted;

    unsafe impl GlobalAlloc for Counted {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = HELD.try_with(|held| held.set(held.get() + layout.size() as isize));
            System.alloc(layout)
        }

        unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
            let _ = HELD.try_with(|held| held.set(held.get() - layout.size() as isize));
            System.dealloc(at, layout)
        }
    }

    #[global_allocator]
    static COUNTED: Counted = Counted;

    /// 36,000 episodes' probes, 151 MB as a file, held about 1.6 GB of memory (a sponsor's PC,
    /// 2026-12-24). `ffprobe-episode.json` is ffprobe's own answer for an episode with two audio
    /// tracks.
    #[test]
    fn probes_hold_about_the_memory_their_file_takes() {
        let path = std::env::temp_dir().join(format!("rex-addons-probes-held-{}.json", std::process::id()));
        let probe: Json = serde_json::from_str(include_str!("../tests/fixtures/ffprobe-episode.json")).unwrap();
        let id = |n| format!("show/season/episode-{n}");
        let before = HELD.get();
        let mut made = Probes::default();
        for n in 0..500 {
            made.insert(id(n), &probe);
        }
        let inserted = HELD.get() - before;
        made.save(&path).unwrap();
        let file = std::fs::metadata(&path).unwrap().len() as isize;
        let before = HELD.get();
        let read = Probes::read(&path);
        let loaded = HELD.get() - before;
        for n in [0, 499] {
            assert_eq!((made.get(&id(n)).as_ref(), read.get(&id(n)).as_ref()), (Some(&probe), Some(&probe)));
        }
        let _ = std::fs::remove_file(&path);
        assert!(loaded < file * 3 / 2, "{loaded} bytes read back for a file of {file}");
        assert!(inserted < file * 3 / 2, "{inserted} bytes made for a file of {file}");
    }

    #[test]
    fn a_damaged_file_is_replaced_and_a_missing_one_is_not_made() {
        let path = std::env::temp_dir().join(format!("rex-addons-probes-damaged-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"a": {"format": {}}, "b": {"#).unwrap();
        let mut damaged = Probes::read(&path);
        assert!(damaged.get("a").is_none());
        damaged.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        std::fs::remove_file(&path).unwrap();
        Probes::read(&path).save(&path).unwrap();
        assert!(!path.exists());
    }
}
