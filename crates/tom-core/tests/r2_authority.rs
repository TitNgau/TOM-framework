use tom_core::{
    ContentRange, Domain, Edit, Error, Model, ObjectVersion, OpenProperty, OwnedProperty,
    PlacementSpec, Position, PropertyRef, Span, TextAnchor, TextOrigin, TextUnit, TextVersion,
    Time, VisualVersion,
};

fn origin() -> TextOrigin {
    TextOrigin::Human {
        author: "r2 test".into(),
    }
}

fn interval(a: i64, b: i64) -> Span {
    Span::new(Time::new(a, 3).unwrap(), Time::new(b, 3).unwrap()).unwrap()
}

#[test]
fn standalone_text_immutable_versions_idempotence_and_independent_issuer() {
    let mut model = Model::new().unwrap();
    let first = model.new_object_ref().unwrap();
    let empty = model.new_object_ref().unwrap();
    let white = model.new_object_ref().unwrap();
    let object = ObjectVersion::Text(TextVersion::new(first, "甲e\u{301}👩‍💻乙", origin()).unwrap());
    let initial = model.revision();
    let initial_contents = [
        Edit::RegisterObject(object.clone()),
        Edit::RegisterObject(ObjectVersion::Text(
            TextVersion::new(empty, "", origin()).unwrap(),
        )),
        Edit::RegisterObject(ObjectVersion::Text(
            TextVersion::new(white, " \n\t", origin()).unwrap(),
        )),
    ];
    let active = model.commit(initial, initial_contents).unwrap();
    assert_eq!(
        model.commit(active, [Edit::RegisterObject(object.clone())]),
        Ok(active)
    );
    let text = model.query().text_version(&first).unwrap();
    assert_eq!(text.select(1, 3), Ok("e\u{301}"));
    assert_eq!(text.select(3, 6), Ok("👩‍💻"));
    assert_eq!(text.select(7, 7), Ok(""));
    assert_eq!(text.select(7, 8), Err(Error::IncompatibleRange));
    assert_eq!(
        model.query().text_version(&empty).unwrap().select(0, 0),
        Ok("")
    );
    assert_eq!(
        model.query().text_version(&white).unwrap().content(),
        Ok(" \n\t")
    );

    let second = model.next_object_ref(first.identity()).unwrap();
    let different = ObjectVersion::Visual(VisualVersion {
        key: second,
        resource: "still".into(),
        width: 2,
        height: 2,
        boundaries: vec![],
        sha256: [1; 32],
    });
    assert_eq!(
        model.commit(active, [Edit::RegisterObject(different)]),
        Err(Error::ObjectKindMismatch)
    );
    let second_text = ObjectVersion::Text(TextVersion::new(second, "新版", origin()).unwrap());
    let edited = model
        .commit(active, [Edit::RegisterObject(second_text.clone())])
        .unwrap();
    let undone = model.undo(edited).unwrap();
    assert!(model.query().object(&second).is_none());
    assert_eq!(model.query().retained_object(&second), Some(&second_text));
    assert_eq!(
        model.commit(undone, [Edit::RegisterObject(second_text)]),
        Ok(undone)
    );
    assert!(model.query().object(&second).is_none());
    let conflicting = ObjectVersion::Text(TextVersion::new(second, "不同", origin()).unwrap());
    assert_eq!(
        model.commit(undone, [Edit::RegisterObject(conflicting)]),
        Err(Error::ImmutableVersion)
    );
    let third = model.next_object_ref(first.identity()).unwrap();
    assert_eq!(third.version(), 3);
    let after = model
        .commit(undone, [Edit::ReactivateObject(second)])
        .unwrap();
    assert!(model.query().object(&second).is_some());
    assert_eq!(model.redo(after), Err(Error::NoHistory));
    let mut fork = model.fork().unwrap();
    assert_ne!(model.issuer(), fork.issuer());
    assert_eq!(
        fork.next_object_ref(first.identity()),
        Err(Error::ForeignIssuer)
    );
    let foreign = ObjectVersion::Text(TextVersion::new(third, "独立改编", origin()).unwrap());
    assert_eq!(
        fork.commit(fork.revision(), [Edit::RegisterObject(foreign)]),
        Err(Error::ForeignIssuer)
    );
    let independent = fork.new_object_ref().unwrap();
    let copy = ObjectVersion::Text(TextVersion::new(independent, "新版", origin()).unwrap());
    fork.commit(fork.revision(), [Edit::RegisterObject(copy)])
        .unwrap();
    assert_ne!(second, independent);
    assert_eq!(
        fork.query().text_version(&independent).unwrap().sha256(),
        fork.query().text_version(&second).unwrap().sha256()
    );
    let anchor = TextAnchor {
        text: first,
        unit: TextUnit::Utf8Scalar,
        start: 0,
        end: 1,
    };
    assert_eq!(fork.query().text(&anchor), Ok("甲"));
}

#[test]
fn placement_properties_atomicity_paging_and_history() {
    let mut model = Model::new().unwrap();
    let key = model.new_object_ref().unwrap();
    let object = ObjectVersion::Text(TextVersion::new(key, "分镜", origin()).unwrap());
    let placement = PlacementSpec {
        domain: "time".into(),
        object: key,
        source: Some(ContentRange::TextScalars { start: 0, end: 2 }),
        position: Position::Time(interval(1, 4)),
    };
    let text_property = PropertyRef::new("language", 1).unwrap();
    let property = OwnedProperty {
        owner: key,
        provenance: "manual".into(),
        property: OpenProperty {
            key: text_property.clone(),
            representation: "org.tom.lang".into(),
            value: "\"zh\"".into(),
        },
    };
    let registered = model
        .commit(
            model.revision(),
            [
                Edit::RegisterObject(object.clone()),
                Edit::CreateDomain {
                    id: "time".into(),
                    domain: Domain::Timeline,
                },
                Edit::CreateDomain {
                    id: "doc".into(),
                    domain: Domain::Document,
                },
                Edit::CreateDomain {
                    id: "plane".into(),
                    domain: Domain::Plane { unit: "px".into() },
                },
                Edit::CreatePlacement {
                    id: "scene".into(),
                    spec: placement.clone(),
                },
                Edit::RegisterOwnedProperty(property.clone()),
            ],
        )
        .unwrap();
    assert_eq!(
        model.query().owned_property(&text_property),
        Some(&property)
    );
    let before = model.checkpoint();
    model
        .verify_edits(registered, [Edit::RemovePlacement { id: "scene".into() }])
        .unwrap();
    assert_eq!(model.checkpoint(), before);
    let mut bad = placement.clone();
    bad.position = Position::Order(10);
    assert_eq!(
        model.commit(
            registered,
            [
                Edit::RemovePlacement { id: "scene".into() },
                Edit::CreatePlacement {
                    id: "bad".into(),
                    spec: bad
                },
            ]
        ),
        Err(Error::IncompatibleRange)
    );
    assert_eq!(model.checkpoint(), before);
    let mut moved = placement.clone();
    moved.position = Position::Time(interval(4, 7));
    let updated = model
        .commit(
            registered,
            [Edit::ChangePlacement {
                id: "scene".into(),
                spec: moved.clone(),
            }],
        )
        .unwrap();
    let old_generation = model.query().placement("scene").unwrap().generation;
    assert_eq!(
        model.commit(registered, [Edit::RemovePlacement { id: "scene".into() }]),
        Err(Error::Conflict)
    );
    let undone = model.undo(updated).unwrap();
    assert_eq!(model.query().placement("scene").unwrap().spec, placement);
    let checkpoint = model.checkpoint();
    assert!(matches!(
        Model::restore(checkpoint.clone()),
        Err(Error::IssuerBusy)
    ));
    drop(model);
    let mut restored = Model::restore(checkpoint).unwrap();
    assert_ne!(restored.revision(), undone);
    assert_eq!(restored.history_depth(), (1, 1));
    restored
        .commit(
            restored.revision(),
            [Edit::ChangePlacement {
                id: "scene".into(),
                spec: moved,
            }],
        )
        .unwrap();
    assert!(restored.query().placement("scene").unwrap().generation > old_generation);
    assert_eq!(restored.redo(restored.revision()), Err(Error::NoHistory));
    assert_eq!(restored.query().object(&key), Some(&object));

    restored
        .commit(
            restored.revision(),
            [
                Edit::CreatePlacement {
                    id: "end".into(),
                    spec: PlacementSpec {
                        domain: "doc".into(),
                        object: key,
                        source: None,
                        position: Position::Order(20),
                    },
                },
                Edit::CreatePlacement {
                    id: "first".into(),
                    spec: PlacementSpec {
                        domain: "doc".into(),
                        object: key,
                        source: None,
                        position: Position::Order(10),
                    },
                },
                Edit::CreatePlacement {
                    id: "canvas".into(),
                    spec: PlacementSpec {
                        domain: "plane".into(),
                        object: key,
                        source: None,
                        position: Position::Rect {
                            x: 10,
                            y: -3,
                            width: 2,
                            height: 3,
                        },
                    },
                },
            ],
        )
        .unwrap();
    let page = restored.query().placements("doc", 1, None).unwrap();
    assert_eq!(page.entries[0].0, "first");
    let cursor = page.next.unwrap();
    assert_eq!(
        restored
            .query()
            .placements("doc", 1, Some(&cursor))
            .unwrap()
            .entries[0]
            .0,
        "end"
    );
    restored
        .commit(
            restored.revision(),
            [Edit::CreatePlacement {
                id: "middle".into(),
                spec: PlacementSpec {
                    domain: "doc".into(),
                    object: key,
                    source: None,
                    position: Position::Order(15),
                },
            }],
        )
        .unwrap();
    assert!(matches!(
        restored.query().placements("doc", 1, Some(&cursor)),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        restored.query().placements("doc", 1025, None),
        Err(Error::ResourceLimit)
    ));
    assert_eq!(
        restored
            .query()
            .placements("doc", 10, None)
            .unwrap()
            .entries
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        ["first", "middle", "end"]
    );
}
