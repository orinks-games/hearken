//! A fresh release key authenticates a small catalog at sounds.pak. Each
//! encrypted catalog row is a 16-byte opaque file ID and a 32-byte pack key.
//! Children are ordinary v2 packs. They keep their filenames when edited, so
//! an update replaces a game in place. Only listed children are ever opened.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use super::{Pack, Sound, Written};

pub(super) const MAGIC: [u8; 4] = *b"HKPC";
const HEADER: &[u8; 8] = b"HKPC\x01\0\0\0";
const LIMIT: u64 = 1024 * 1024;
const ROW: usize = 16 + 32;

pub(super) fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn part_path(catalog: &Path, id: &[u8]) -> PathBuf {
    // Neither the file list nor a released ZIP index should reveal game names.
    let name: String = id.iter().map(|b| format!("{b:02x}")).collect();
    catalog
        .with_file_name("sound-packs")
        .join(format!("{name}.pak"))
}

fn derive<const N: usize>(seed: &[u8; 32], purpose: &[u8], context: &[u8]) -> [u8; N] {
    let mut key = [0; N];
    Hkdf::<Sha256>::new(Some(purpose), seed)
        .expand(context, &mut key)
        .expect("a pack key or file ID fits HKDF-SHA256");
    key
}

/// Pack each top-level sound folder separately. Files at the root form one
/// more group. Pass a fresh random catalog key for every build and a stable
/// game-specific seed. Never use the seed itself as a pack or catalog key.
pub fn write_grouped(
    dir: &Path,
    out: &Path,
    catalog_key: &[u8; 32],
    seed: &[u8; 32],
) -> io::Result<Written> {
    let (sounds, written) = super::collect(dir)?;
    let mut groups = BTreeMap::<String, Vec<Sound>>::new();
    for sound in sounds {
        let folder = sound.0.split_once('/').map_or("", |(folder, _)| folder);
        groups.entry(folder.to_owned()).or_default().push(sound);
    }

    if groups.len() as u64 > (LIMIT - 4 - super::TAG_LEN) / ROW as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "too many sound folders",
        ));
    }
    let mut rows = Vec::with_capacity(groups.len() * ROW);
    let mut ids = HashSet::new();
    for (folder, sounds) in groups {
        let id = derive::<16>(seed, b"hearken/pack/folder-id/v1", folder.as_bytes());
        if !ids.insert(id) {
            return Err(io::Error::other("duplicate sound pack ID"));
        }

        // V2 numbers its nonces from zero. A change in any input to the
        // index, associated data or payload must therefore change the key.
        // Keep this encoding tied to the v2 writer, with lengths explicit.
        let mut content = Sha256::new();
        content.update(id);
        content.update((sounds.len() as u64).to_le_bytes());
        let mut hashes = Vec::with_capacity(sounds.len());
        for (name, path, len) in &sounds {
            let hash = digest(&fs::read(path)?);
            content.update((name.len() as u64).to_le_bytes());
            content.update(name.as_bytes());
            content.update(len.to_le_bytes());
            content.update(hash);
            hashes.push(hash);
        }
        let key = derive::<32>(seed, b"hearken/pack/v2/content-key/v1", &content.finalize());
        // Recheck each file before sealing, including same-length edits
        // during a build. Memory use stays proportional to the largest clip.
        super::write_part(&sounds, &part_path(out, &id), &key, Some(&hashes))?;
        rows.extend_from_slice(&id);
        rows.extend_from_slice(&key);
    }

    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut catalog = HEADER.to_vec();
    catalog.extend(super::seal(catalog_key, 0, HEADER, &rows)?);
    fs::write(out, catalog)?;
    Ok(written)
}

pub(super) fn open_catalog(file: File, path: &Path, catalog_key: &[u8; 32]) -> io::Result<Pack> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "invalid sound pack catalog");
    // The magic is already consumed. Bound the read before authenticating
    // the catalog, even if a different kind of file was put here.
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(bad());
    }
    let sealed = bytes.strip_prefix(&HEADER[MAGIC.len()..]).ok_or_else(bad)?;
    let decoded = super::open(catalog_key, 0, HEADER, sealed).ok_or_else(bad)?;
    let (rows, trailing) = decoded.as_chunks::<ROW>();
    if !trailing.is_empty() {
        return Err(bad());
    }

    let mut pack = Pack {
        sources: Vec::new(),
        entries: Default::default(),
    };
    for row in rows {
        let (id, key) = row.split_at(16);
        let file = File::open(part_path(path, id))?;
        // A child may never redirect to another catalog.
        let part = Pack::open_part(file, key.try_into().map_err(|_| bad())?)?;
        let source = pack.sources.len();
        pack.sources.extend(part.sources);
        for (name, mut entry) in part.entries {
            entry.source = source;
            if pack.entries.insert(name, entry).is_some() {
                return Err(bad());
            }
        }
    }
    Ok(pack)
}
