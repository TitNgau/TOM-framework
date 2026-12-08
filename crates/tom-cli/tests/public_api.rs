use std::{fs, path::PathBuf, process::Command};
use tom_core::{
    Description, DescriptionScope, Edit, Error, ObjectVersion, Precision, PropertyRef,
    PropertyVersion, Span, Time, Use,
};
use tom_local::{Project, hex_digest, inspect_pcm};

const PCM_SHA256: &str = "107402b2d03ca1b7e4db4851a21e9f6b8f4361b31e5c96a13760e75b33180c4b";

fn range(a: i64, b: i64) -> Span {
    Span::new(Time::new(a, 2).unwrap(), Time::new(b, 2).unwrap()).unwrap()
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn actual_pcm_binding_history_and_independent_cli() {
    let home = Temp(std::env::temp_dir().join(format!("tom-api-{}", std::process::id())));
    fs::create_dir(&home.0).unwrap();
    let original =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/f1/markers.s16le");
    let copy = home.0.join("copy.s16le");
    fs::copy(&original, &copy).unwrap();
    let root = home.0.join("project");
    let mut project = Project::create(&root).unwrap();
    let source = project.new_object_ref().unwrap();
    let audio = inspect_pcm(source, "markers", &original, 48_000).unwrap();
    assert_eq!(audio.pcm.frames, 192_000);
    assert_eq!(hex_digest(&audio.sha256), PCM_SHA256);
    let property = PropertyRef::new("note", 1).unwrap();
    let base = project
        .commit(
            project.query().revision(),
            [
                Edit::RegisterObject(ObjectVersion::Audio(audio.clone())),
                Edit::RegisterProperty(PropertyVersion {
                    key: property.clone(),
                    text: "manual test".into(),
                    provenance: "fixture annotation".into(),
                    precision: Precision::Segment,
                }),
                Edit::AddUse {
                    id: "A".into(),
                    usage: Use {
                        object: source,
                        source: range(2, 6),
                        target: range(0, 4),
                    },
                },
                Edit::AddUse {
                    id: "B".into(),
                    usage: Use {
                        object: source,
                        source: range(4, 8),
                        target: range(20, 24),
                    },
                },
                Edit::AddDescription {
                    id: "note".into(),
                    description: Description {
                        object: source,
                        property,
                        scope: DescriptionScope::Exact(range(3, 5)),
                    },
                },
            ],
        )
        .unwrap();
    project.bind_pcm(&source, &original).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let invalid = home.0.join(std::ffi::OsString::from_vec(vec![0xff]));
        assert!(matches!(
            project.bind_pcm(&source, invalid),
            Err(tom_local::Error::InvalidBindingPath)
        ));
    }
    project.bind_pcm(&source, &copy).unwrap(); // The path changes independently of the authority revision.
    assert_eq!(project.query().revision(), base);
    assert_eq!(project.query().audio(&source), Some(&audio));
    let mut changed = fs::read(&copy).unwrap();
    changed[0] ^= 1;
    fs::write(&copy, changed).unwrap();
    assert!(matches!(
        project.verify_pcm(&source),
        Err(tom_local::Error::ResourceMismatch)
    ));
    assert!(matches!(
        project.bind_pcm(&source, &copy),
        Err(tom_local::Error::ResourceMismatch)
    ));
    project.bind_pcm(&source, &original).unwrap();
    let moved = project
        .commit(
            base,
            [Edit::MoveUse {
                id: "A".into(),
                start: Time::new(5, 1).unwrap(),
            }],
        )
        .unwrap();
    let undone = project.undo(moved).unwrap();
    assert_eq!(
        project
            .query()
            .project("note", "A")
            .unwrap()
            .unwrap()
            .target_overlap,
        range(1, 3)
    );
    project.save().unwrap();
    let show = || {
        Command::new(env!("CARGO_BIN_EXE_tom"))
            .arg("show")
            .arg(&root)
            .args([source.to_string().as_str(), "note", "A"])
            .output()
            .unwrap()
    };
    let busy = show();
    assert!(!busy.status.success());
    assert!(String::from_utf8_lossy(&busy.stderr).contains("already has a writer"));
    drop(project);
    let shown = show();
    assert!(
        shown.status.success(),
        "{}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(json["status"]["saved_revision"], undone.to_string());
    assert_ne!(json["status"]["current_revision"], undone.to_string());
    assert_eq!(json["usage"]["target"], serde_json::json!([[0, 1], [2, 1]]));
    let mut reloaded = Project::open(&root).unwrap();
    assert!(matches!(
        reloaded.redo(undone),
        Err(tom_local::Error::Core(Error::Conflict))
    ));
    assert_eq!(reloaded.history_depth(), (1, 1));
    let redone = reloaded.redo(reloaded.query().revision()).unwrap();
    assert_eq!(redone.sequence(), 4);
    assert_eq!(
        reloaded
            .query()
            .project("note", "A")
            .unwrap()
            .unwrap()
            .target_overlap,
        range(11, 13)
    );
    assert_eq!(
        reloaded
            .query()
            .project("note", "B")
            .unwrap()
            .unwrap()
            .target_overlap,
        range(20, 21)
    );
    assert_eq!(
        reloaded.query().description("note").unwrap().scope,
        DescriptionScope::Exact(range(3, 5))
    );
    assert_eq!(reloaded.verify_pcm(&source).unwrap(), audio.sha256);
    assert_eq!(
        inspect_pcm(source, "markers", &original, 48_000).unwrap(),
        audio
    );
}
