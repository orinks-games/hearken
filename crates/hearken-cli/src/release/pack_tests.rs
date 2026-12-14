use super::{folder_seed, pack_sounds, Project};
use hearken_update::{index, partial, Install};
use std::fs;
use std::io::Write;
use std::path::Path;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

#[test]
fn grouped_build_checks_the_reader_before_packing() {
    let tmp = tempfile::tempdir().unwrap();
    let mut project = Project::for_tests("example");
    project.dir = tmp.path().to_owned();
    let seal = hearken_seal::Key::generate().unwrap();
    assert!(folder_seed(&project, Some(&seal)).unwrap().is_none());
    project.pack = true;
    project.pack_by_folder = true;
    let lock = project.dir.join("Cargo.lock");
    let reader = "[[package]]\nname = \"hearken-pack\"\nversion = \"0.2.0\"\n";
    assert!(folder_seed(&project, Some(&seal)).is_err());
    fs::write(&lock, reader.replace("0.2", "0.1")).unwrap();
    assert!(folder_seed(&project, Some(&seal)).is_err());
    fs::write(&lock, reader.repeat(2)).unwrap();
    assert!(folder_seed(&project, Some(&seal)).is_err());
    fs::write(&lock, reader).unwrap();
    assert_eq!(
        folder_seed(&project, Some(&seal)).unwrap(),
        Some(seal.sound_pack_seed("example"))
    );
}

fn archive(root: &Path, stage: &Path, mac: bool) -> index::Index {
    let path = root.join("release.zip");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let (exe, resources) = if mac {
        (
            "Example.app/Contents/MacOS/example",
            "Example.app/Contents/Resources/",
        )
    } else {
        ("example.exe", "")
    };
    zip.start_file(format!("Example-2/{exe}"), options).unwrap();
    zip.write_all(b"updated").unwrap();
    let mut add = |name: &str| {
        zip.start_file(format!("Example-2/{resources}{name}"), options)
            .unwrap();
        zip.write_all(&fs::read(stage.join(name)).unwrap()).unwrap();
    };
    add("sounds.pak");
    for f in fs::read_dir(stage.join("sound-packs")).unwrap() {
        add(&format!(
            "sound-packs/{}",
            f.unwrap().file_name().to_str().unwrap()
        ));
    }
    zip.finish().unwrap();
    index::build(&path).unwrap()
}

fn exercise_update(mac: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let src = root.join("sounds");
    fs::create_dir_all(src.join("large")).unwrap();
    fs::create_dir_all(src.join("small")).unwrap();
    fs::write(src.join("large/theme.ogg"), vec![2; 1_100_000]).unwrap();
    fs::write(src.join("small/tick.wav"), vec![3; 100_000]).unwrap();
    fs::write(src.join("credits.txt"), "credits").unwrap();

    let app = root.join("Example-1/Example.app");
    let (old, install) = if mac {
        (
            app.join("Contents/Resources"),
            Install::Bundle {
                app,
                exe: "Contents/MacOS/example".into(),
            },
        )
    } else {
        let dir = root.join("Example-1");
        (
            dir.clone(),
            Install::Folder {
                dir,
                exe: "example.exe".into(),
            },
        )
    };
    let stage = root.join("next");
    let seed = [7; 32];
    let plan =
        || partial::plan_from_index(archive(root, &stage, mac), &install, Default::default());
    pack_sounds(&src, &old, &[1; 32], None).unwrap();
    pack_sounds(&src, &stage, &[2; 32], Some(&seed)).unwrap();
    assert_eq!(
        fs::read(stage.join("sounds/credits.txt")).unwrap(),
        b"credits"
    );
    // No part exists before the first migration.
    assert!(plan().is_none());
    pack_sounds(&src, &old, &[3; 32], Some(&seed)).unwrap();
    let code_only = plan().unwrap();
    assert_eq!(code_only.reuse.len(), 2);
    assert!(code_only.download_size() < 4096);

    // A same-size change must invalidate just the smaller group's bytes.
    fs::write(src.join("small/tick.wav"), vec![4; 100_000]).unwrap();
    pack_sounds(&src, &stage, &[4; 32], Some(&seed)).unwrap();
    let sound_edit = plan().unwrap();
    assert_eq!(sound_edit.reuse.len(), 1);
    assert!((100_000..105_000).contains(&sound_edit.download_size()));
    let kept = sound_edit.reuse.values().next().unwrap();
    fs::write(kept, vec![0; fs::metadata(kept).unwrap().len() as usize]).unwrap();
    assert!(plan().is_none(), "damaged local audio cannot be reused");
}

#[test]
fn windows_update_only_fetches_changed_sound_folders() {
    exercise_update(false);
}

#[test]
fn mac_update_only_fetches_changed_sound_folders() {
    exercise_update(true);
}
