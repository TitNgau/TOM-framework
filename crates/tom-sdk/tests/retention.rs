use serde_json::json;
use std::{fs, path::PathBuf};
use tom_local::Project;
use tom_sdk::{
    Access, Cancel, Session,
    exchange::{Document, Header, Row, write},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cancelled_import_and_missing_extension_have_no_partial_publication() {
    let dir = Scratch(std::env::temp_dir().join(format!("tom-retention-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let project = Project::create(dir.0.join("model")).unwrap();
    let revision = project.query().revision();
    let mut session = Session::open(project, &dir.0, &dir.0, &dir.0).unwrap();
    let mut bytes = Vec::new();
    write(
        &Header::new("opaque".into()),
        [Row::Extension {
            id: "alien".into(),
            schema: "other.exchange.v9".into(),
            links: vec![],
            payload: json!({"decimal":"9007199254740993.125"}),
        }],
        &mut bytes,
    )
    .unwrap();
    let doc = Document::open(bytes.as_slice()).unwrap();
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(
        session
            .import_text_exchange(Access::Full, revision, &doc, &[], &cancel)
            .is_err()
    );
    assert_eq!(
        session
            .call(Access::Query, &json!({"op":"revision"}))
            .unwrap()["history"],
        json!([0, 0])
    );
    assert!(!dir.0.join("model/exchange").exists());

    let revision = session
        .import_text_exchange(Access::Full, revision, &doc, &[], &Cancel::default())
        .unwrap();
    let mut out = Vec::new();
    session
        .export_text_exchange(Access::Read, &doc.digest, &mut out)
        .unwrap();
    assert_eq!(bytes, out);
    session.call(Access::Full,&json!({"op":"edit","expected":revision,"edits":[{"RemoveRelation":{"id":format!("tom:{}:alien",doc.digest)}}]})).unwrap();
    let error = session
        .call(
            Access::Full,
            &json!({"op":"text_exchange_export","digest":doc.digest,"file":"lost.tom"}),
        )
        .unwrap_err();
    assert!(matches!(error, tom_sdk::Error::Conflict));
    assert!(!dir.0.join("lost.tom").exists());
}

#[test]
fn ingress_cancellation_after_the_first_edit_restores_state_and_catalog() {
    use tom_core::{Edit, Error, ObjectVersion, TextOrigin, TextVersion};
    let dir =
        Scratch(std::env::temp_dir().join(format!("tom-ingress-cancel-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let mut project = Project::create(dir.0.join("model")).unwrap();
    let first = "00000000000000000000000000000001:00000000000000000000000000000001@4"
        .parse()
        .unwrap();
    let second = "00000000000000000000000000000001:00000000000000000000000000000002@9"
        .parse()
        .unwrap();
    let edit = |key| {
        Edit::AdmitObject(ObjectVersion::Text(
            TextVersion::new(key, "transcript", TextOrigin::Unspecified).unwrap(),
        ))
    };
    let revision = project.query().revision();
    let mut checks = 0;
    let result = project.import_verified(revision, vec![edit(first), edit(second)], vec![], || {
        checks += 1;
        if checks == 2 {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    });
    assert!(matches!(
        result,
        Err(tom_local::Error::Core(Error::Cancelled))
    ));
    assert_eq!(project.query().revision(), revision);
    assert_eq!(project.history_depth(), (0, 0));
    assert!(project.query().retained_object(&first).is_none());
    assert!(project.query().retained_object(&second).is_none());
    project
        .import_verified(revision, vec![edit(first), edit(second)], vec![], || Ok(()))
        .unwrap();
    assert_eq!(project.history_depth(), (1, 0));
}
