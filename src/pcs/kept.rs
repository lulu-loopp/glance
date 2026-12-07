//! What this PC last knew of each PC paired (its hardware, its samples of the longest chart span, the folders its
//! storage component tells of), kept on disk a while after it changes and read back as Glance starts: a PC first shown
//! after a start shows its readings from before, dimmed, as it is reached (see `pcs::status`), not a page saying it is
//! being reached.

use super::{Machine, StaticInfo};
use crate::reading::Sample;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const FILE: &str = "pcs-seen.bin";
/// How long after what is known of a PC changes it is kept (what changes meanwhile kept with it).
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// The most bytes what is kept may unpack to (what was kept by this, many times over).
const UNPACKED_MOST: usize = 64 << 20;

/// What is kept of a PC.
#[derive(Serialize, Deserialize)]
struct Kept {
    info: StaticInfo,
    interval_ms: u64,
    samples: Vec<Sample>,
    #[serde(default)]
    folders: Vec<crate::folders::Folder>,
}

/// Whether what is known of a PC changed since it was last kept.
static UNSAVED: AtomicBool = AtomicBool::new(false);

/// What is known of a PC changed: kept in a while.
pub(super) fn changed() {
    UNSAVED.store(true, Ordering::Relaxed);
}

/// The PCs kept in `dir` as Glance last ran, each by its fingerprint, as known before it is reached: its readings from
/// before (none where nothing was kept, or what was kept does not read).
pub(super) fn load(dir: &Path) -> HashMap<String, Machine> {
    let Ok(packed) = std::fs::read(dir.join(FILE)) else { return HashMap::new() };
    let Ok(json) = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, UNPACKED_MOST) else { return HashMap::new() };
    let Ok(kept) = serde_json::from_slice::<HashMap<String, Kept>>(&json) else { return HashMap::new() };
    kept.into_iter()
        .map(|(pc, kept)| {
            let mut machine = Machine { info: Some(Arc::new(kept.info)), interval_ms: kept.interval_ms, folders: Arc::new(kept.folders), ..Machine::default() };
            let keep = machine.keep();
            for sample in kept.samples {
                machine.seen.note(&sample);
                machine.history.push(sample, keep);
            }
            (pc, machine)
        })
        .collect()
}

/// `machines` kept in `dir`, those whose hardware and readings are known, whole or not at all.
fn save(dir: &Path, machines: &HashMap<String, Machine>) -> std::io::Result<()> {
    let kept: HashMap<&String, Kept> = machines
        .iter()
        .filter_map(|(pc, machine)| {
            let info = machine.info.as_deref()?.clone();
            let samples: Vec<Sample> = machine.history.samples().iter().map(|sample| Sample::clone(sample)).collect();
            (!samples.is_empty()).then(|| (pc, Kept { info, interval_ms: machine.interval_ms, samples, folders: machine.folders.to_vec() }))
        })
        .collect();
    let json = serde_json::to_vec(&kept).map_err(std::io::Error::other)?;
    std::fs::create_dir_all(dir)?;
    crate::elevation::write_in_place(dir, FILE, &miniz_oxide::deflate::compress_to_vec(&json, 6))
}

/// What is known of the PCs kept in `dir` a while after it changes, as long as Glance runs.
pub(super) fn keep(dir: &Path) {
    loop {
        std::thread::sleep(SAVE_EVERY);
        if !UNSAVED.swap(false, Ordering::Relaxed) {
            continue;
        }
        let saved = save(dir, &super::MACHINES.lock().unwrap());
        if let Err(error) = saved {
            crate::journal::note(format!("pcs: what is known of the paired PCs not kept ({error})"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PC kept is read back as it was known: its hardware, its interval, its samples in order and its folders; one
    /// whose readings were never told is not kept; what does not read is nothing kept.
    #[test]
    fn what_was_known_of_a_pc_is_read_back() {
        let dir = crate::settings::local_dir().join("pcs-seen");
        let mut known = Machine { info: Some(Arc::new(crate::ui::view::tests::info())), interval_ms: 1000, ..Machine::default() };
        for t in [1_000, 2_000, 3_000] {
            known.history.push(Sample { t, cpu: Some(t as f32 / 100.0), ..crate::ui::view::tests::sample(None, None, None) }, 10);
        }
        let machines = HashMap::from([("AA".to_string(), known), ("BB".to_string(), Machine::default())]);
        save(&dir, &machines).unwrap();
        let read = load(&dir);
        assert_eq!(read.len(), 1);
        let machine = &read["AA"];
        assert_eq!(machine.interval_ms, 1000);
        assert!(machine.info.is_some());
        assert_eq!(machine.history.samples().iter().map(|sample| (sample.t, sample.cpu)).collect::<Vec<_>>(), [(1_000, Some(10.0)), (2_000, Some(20.0)), (3_000, Some(30.0))]);
        std::fs::write(dir.join(FILE), b"not kept so").unwrap();
        assert!(load(&dir).is_empty());
    }
}
