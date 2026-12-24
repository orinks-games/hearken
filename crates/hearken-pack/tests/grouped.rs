use hearken_pack::{write_grouped, Pack};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(root: &Path) -> PathBuf {
    let dir = root.join("source");
    fs::create_dir_all(dir.join("first/nested")).unwrap();
    fs::create_dir_all(dir.join("second")).unwrap();
    for (file, bytes) in [
        ("first/nested/chime.wav", "unused"),
        ("first/nested/chime.OGG", "chime"),
        ("second/tick.wav", "tick"),
        ("bell.mp3", "bell"),
        ("credits.txt", "credit"),
    ] {
        fs::write(dir.join(file), bytes).unwrap();
    }
    dir
}

fn parts(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(root.join("sound-packs"))
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let id = path.file_stem().unwrap().to_str().unwrap();
            assert!(id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()));
            (path.file_name().unwrap().into(), fs::read(path).unwrap())
        })
        .collect()
}

#[test]
fn catalog_routes_reads_and_cached_clips_to_the_right_pack() {
    let tmp = tempfile::tempdir().unwrap();
    let src = fixture(tmp.path());
    let out = tmp.path().join("sounds.pak");
    let written = write_grouped(&src, &out, &[1; 32], &[2; 32]).unwrap();
    assert_eq!(written.sounds, 3);
    assert_eq!(written.others, [PathBuf::from("credits.txt")]);
    let mut pack = Pack::open(&out, &[1; 32]).unwrap();
    assert_eq!(pack.len(), 3);
    let cached = pack.read_sealed("first/nested/chime").unwrap().unwrap();
    assert_eq!(pack.read("second/tick").unwrap().unwrap(), b"tick");
    assert_eq!(pack.read("bell").unwrap().unwrap(), b"bell");
    assert_eq!(pack.unseal(&cached).unwrap(), b"chime");
    assert!(!pack.contains("credits"));
    assert!(pack.read("missing").unwrap().is_none());
}

#[test]
fn fresh_catalog_reuses_only_unchanged_folders_with_the_same_seed() {
    let tmp = tempfile::tempdir().unwrap();
    let src = fixture(tmp.path());
    let build = |n, seed| {
        let stage = tmp.path().join(format!("stage-{n}"));
        let out = stage.join("sounds.pak");
        write_grouped(&src, &out, &[n; 32], &[seed; 32]).unwrap();
        (fs::read(out).unwrap(), parts(&stage))
    };
    let (catalog, old) = build(1, 9);
    let (next, unchanged) = build(2, 9);
    assert_ne!(catalog, next);
    assert_eq!(old.len(), 3);
    assert_eq!(old, unchanged);
    let (_, rotated) = build(3, 8);
    assert!(old.keys().all(|k| !rotated.contains_key(k)));

    let path = src.join("second/tick.wav");
    fs::write(&path, b"tock").unwrap();
    let (_, edited) = build(4, 9);
    let changed = |a: &BTreeMap<PathBuf, Vec<u8>>, b: &BTreeMap<PathBuf, Vec<u8>>| {
        assert!(a.keys().eq(b.keys()));
        assert_eq!(a.iter().filter(|(k, v)| b[*k] != **v).count(), 1);
    };
    changed(&old, &edited);
    fs::rename(&path, src.join("second/tock.wav")).unwrap();
    let (_, renamed) = build(5, 9);
    changed(&edited, &renamed);
    fs::write(path, b"tick").unwrap();
    let (_, added) = build(6, 9);
    changed(&renamed, &added);
}

#[test]
fn catalog_rejects_wrong_keys_and_missing_swapped_or_damaged_files() {
    let tmp = tempfile::tempdir().unwrap();
    let src = fixture(tmp.path());
    let out = tmp.path().join("sounds.pak");
    let key = [1; 32];
    write_grouped(&src, &out, &key, &[2; 32]).unwrap();
    let open = || Pack::open(&out, &key);
    assert!(Pack::open(&out, &[3; 32]).is_err());
    let catalog = fs::read(&out).unwrap();
    let mut damaged = catalog.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&out, damaged).unwrap();
    assert!(open().is_err());
    fs::write(&out, &catalog).unwrap();
    let mut files = parts(tmp.path()).into_iter();
    let (name, mut bytes) = files.next().unwrap();
    let path = tmp.path().join("sound-packs").join(name);
    fs::remove_file(&path).unwrap();
    assert!(open().is_err());
    fs::write(&path, files.next().unwrap().1).unwrap();
    assert!(open().is_err());
    fs::write(&path, catalog).unwrap();
    assert!(open().is_err());
    fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(open().is_err());
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(path, bytes).unwrap();
    let mut pack = open().unwrap();
    assert_eq!(
        ["first/nested/chime", "second/tick", "bell"]
            .iter()
            .filter(|name| pack.read(name).is_err())
            .count(),
        1
    );
}

#[test]
fn empty_catalog_ignores_unlisted_files_left_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("sounds.pak");
    write_grouped(&fixture(tmp.path()), &out, &[1; 32], &[2; 32]).unwrap();
    let empty = tmp.path().join("empty");
    fs::create_dir(&empty).unwrap();
    write_grouped(&empty, &out, &[3; 32], &[2; 32]).unwrap();
    assert!(Pack::open(&out, &[3; 32]).unwrap().is_empty());
}
