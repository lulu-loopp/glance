//! A drive made up, its index as search would hold it: for tests, and the studio's pictures of the disk organizer.

use crate::search::index::{Changes, Index, Item, Stat, ROOT};

pub const FILE: u32 = 0x20;
pub const FOLDER: u32 = 0x10;

/// A thing a folder holds: a file (its size, when written, its attributes) or a folder (what it holds).
pub enum Thing {
    File(String, u64, i64, u32),
    Folder(String, Vec<Thing>),
}
pub use Thing::{File, Folder};

/// The index of a drive holding `things` at its root.
pub fn drive(things: Vec<Thing>) -> Index {
    let mut index = Index::new(1, true);
    let mut id = 10;
    let mut folders = vec![(ROOT, things)];
    while !folders.is_empty() {
        let mut items_of = Vec::new();
        let mut inner = Vec::new();
        for (folder, things) in folders.drain(..) {
            let mut items = Vec::new();
            for thing in things {
                id += 1;
                match thing {
                    File(name, size, written, attributes) => items.push(Item { name: name.encode_utf16().collect(), id, attributes, tag: 0, stat: Stat { written, size } }),
                    Folder(name, held) => {
                        items.push(Item { name: name.encode_utf16().collect(), id, attributes: FOLDER, tag: 0, stat: Stat::default() });
                        inner.push((folder, name, held));
                    }
                }
            }
            items_of.push((folder, items));
        }
        let before = index.children(&items_of.iter().map(|(folder, _)| *folder).collect());
        let mut changes = Changes::default();
        for (folder, items) in &items_of {
            index.list(*folder, items, before.get(folder).map_or(&[], Vec::as_slice), &mut changes);
        }
        index.finish(changes);
        for (folder, name, held) in inner {
            let mut place = None;
            index.each_in(folder, |at, entry| {
                if entry.folder() && index.name(at) == std::ffi::OsStr::new(&name) {
                    place = Some(at);
                }
            });
            folders.push((place.unwrap(), held));
        }
    }
    index
}
