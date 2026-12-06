use serde_json::json;
use std::{fs, path::PathBuf};
use tom_core::{Edit, OpenProperty, PropertyRef};
use tom_local::Project;
use tom_sdk::{Access, Session};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn unsupported_stored_representation_cannot_silently_disappear() {
    let dir = Scratch(std::env::temp_dir().join(format!("tom-retention-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let mut project = Project::create(dir.0.join("model")).unwrap();
    let revision = project.query().revision();
    let revision = project
        .commit(
            revision,
            [Edit::RegisterOpenProperty(OpenProperty {
                key: PropertyRef::new("alien", 1).unwrap(),
                representation: "other.exchange.v9".into(),
                value: "untranslated".into(),
            })],
        )
        .unwrap();
    project.save().unwrap();
    let mut session = Session::open(project, &dir.0, &dir.0, &dir.0).unwrap();
    let error = session
        .call(
            Access::Full,
            &json!({"op":"write_exchange","file":"lost.tom"}),
        )
        .unwrap_err();
    assert!(error.to_string().contains("cannot be preserved"));
    assert!(!dir.0.join("lost.tom").exists());
    let after = session
        .call(Access::Query, &json!({"op":"revision"}))
        .unwrap();
    assert_eq!(after["revision"], serde_json::to_value(revision).unwrap());
    assert_eq!(after["history"], json!([1, 0]));
}
