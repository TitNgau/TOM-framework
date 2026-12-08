use tom_core::{
    AudioVersion, Description, DescriptionScope, Edit, Error, Model, ObjectId, ObjectRef,
    ObjectVersion, Pcm, Precision, PropertyRef, PropertyVersion, Span, Time, Use,
};

fn time(n: i64, d: i64) -> Time {
    Time::new(n, d).unwrap()
}

fn span(a: i64, b: i64) -> Span {
    Span::new(time(a, 2), time(b, 2)).unwrap()
}

#[test]
fn exact_time_and_mixed_clocks() {
    assert_eq!(time(-4, -6), time(2, 3));
    assert_eq!(time(0, i64::MIN).parts(), (0, 1));
    assert_eq!(Time::new(1, 0), Err(Error::ZeroDenominator));
    assert_eq!(Time::new(i64::MIN, -1), Err(Error::Overflow));
    assert_eq!(Time::new(1, i64::MIN), Err(Error::Overflow));
    assert!(time(1, 48_000) < time(1, 44_100));
    assert_eq!(time(48_000, 48_000), time(44_100, 44_100));
    let ntsc_frame = time(1001, 30_000);
    assert!(ntsc_frame < time(1, 25));
    assert_eq!(ntsc_frame.ceil_sample(48_000), Ok(1602));
    assert_eq!(ntsc_frame.ceil_sample(44_100), Ok(1472));
    assert_eq!(time(1, 44_100).ceil_sample(48_000), Ok(2));
    assert_eq!(ntsc_frame.checked_add(ntsc_frame), Ok(time(1001, 15_000)));
    assert_eq!(time(1, 3).checked_sub(time(1, 2)), Ok(time(-1, 6)));
}

#[test]
fn range_boundaries_and_overflows() {
    assert!(span(1, 2).contains(time(1, 2)));
    assert!(!span(1, 2).contains(time(1, 1)));
    assert_eq!(span(1, 2).intersection(span(2, 3)), None);
    assert_eq!(span(1, 4).intersection(span(2, 5)), Some(span(2, 4)));
    assert_eq!(span(2, 2).absolute_samples(48_000), Ok(48_000..48_000));
    assert_eq!(Span::new(time(1, 1), Time::ZERO), Err(Error::InvalidRange));
    assert_eq!(
        span(-1, 2).absolute_samples(44_100),
        Err(Error::IncompatibleRange)
    );
    assert_eq!(Time::ZERO.ceil_sample(0), Err(Error::IncompatibleRange));
    assert_eq!(
        time(i64::MAX, 1).checked_add(time(1, 1)),
        Err(Error::Overflow)
    );
    assert_eq!(
        time(i64::MIN, 1).checked_sub(time(1, 1)),
        Err(Error::Overflow)
    );
    assert_eq!(time(i64::MAX, 1).ceil_sample(48_000), Err(Error::Overflow));
}

#[test]
fn absolute_conversion_preserves_every_cut() {
    let boundary = |frame: i64| time(frame * 1001, 30_000);
    for rate in [1, 44_100, 48_000] {
        let whole = Span::new(boundary(0), boundary(63))
            .unwrap()
            .absolute_samples(rate)
            .unwrap();
        let mut next_sample = whole.start;
        let mut samples = 0;
        for frame in 0..63 {
            let part = Span::new(boundary(frame), boundary(frame + 1))
                .unwrap()
                .absolute_samples(rate)
                .unwrap();
            assert_eq!(part.start, next_sample);
            next_sample = part.end;
            samples += part.end - part.start;
        }
        assert_eq!(next_sample, whole.end);
        assert_eq!(samples, whole.end - whole.start);
    }
}

fn audio(identity: ObjectId, version: u64) -> AudioVersion {
    AudioVersion {
        key: identity.at(version).unwrap(),
        resource: "fixture".into(),
        pcm: Pcm {
            sample_rate: 48_000,
            frames: 192_000,
        },
        sha256: [7; 32],
    }
}

fn usage(identity: ObjectId, id: &str, version: u64, source: Span, target: Span) -> Edit {
    Edit::AddUse {
        id: id.into(),
        usage: Use {
            object: identity.at(version).unwrap(),
            source,
            target,
        },
    }
}

fn description(identity: ObjectId, id: &str, source: DescriptionScope) -> Edit {
    Edit::AddDescription {
        id: id.into(),
        description: Description {
            object: audio(identity, 1).key,
            property: PropertyRef::new("marker", 1).unwrap(),
            scope: source,
        },
    }
}

fn marker() -> Edit {
    Edit::RegisterProperty(PropertyVersion {
        key: PropertyRef::new("marker", 1).unwrap(),
        text: "synthetic whole segment".into(),
        provenance: "manual fixture".into(),
        precision: Precision::Segment,
    })
}

#[test]
fn projection_requires_a_matching_version_and_explicit_scope() {
    let mut model = Model::new().unwrap();
    let identity = model.new_object_ref().unwrap().identity();
    let mut second_version = audio(identity, 2);
    second_version.pcm.sample_rate = 44_100; // Same bytes, different media interpretation.
    model
        .commit(
            model.revision(),
            [
                marker(),
                Edit::RegisterObject(ObjectVersion::Audio(audio(identity, 1))),
                Edit::RegisterObject(ObjectVersion::Audio(second_version)),
                usage(identity, "A", 1, span(2, 6), span(0, 4)),
                usage(identity, "B", 1, span(4, 8), span(20, 24)),
                usage(identity, "new-version", 2, span(2, 6), span(0, 4)),
                usage(identity, "adjacent", 1, span(5, 7), span(0, 2)),
                description(identity, "exact", DescriptionScope::Exact(span(3, 5))),
                description(identity, "provenance", DescriptionScope::SourceOnly),
            ],
        )
        .unwrap();
    let before = model.checkpoint();
    let query = model.query();
    let a = query.project("exact", "A").unwrap().unwrap();
    let b = query.project("exact", "B").unwrap().unwrap();
    assert_eq!(
        (a.source_overlap, a.target_overlap),
        (span(3, 5), span(1, 3))
    );
    assert_eq!(
        (b.source_overlap, b.target_overlap),
        (span(4, 5), span(20, 21))
    );
    assert_eq!(a.property, b.property);
    assert_eq!(b.property.text, "synthetic whole segment");
    assert_eq!(query.project("exact", "new-version"), Ok(None));
    assert_eq!(query.project("exact", "adjacent"), Ok(None));
    assert_eq!(query.project("provenance", "A"), Ok(None));
    assert_eq!(model.checkpoint(), before);
}

fn move_a(seconds: i64) -> Edit {
    Edit::MoveUse {
        id: "A".into(),
        start: time(seconds, 1),
    }
}

#[test]
fn conflicts_and_partial_failures_preserve_state_and_both_history_branches() {
    let mut model = Model::new().unwrap();
    let identity = model.new_object_ref().unwrap().identity();
    let base = model
        .commit(
            model.revision(),
            [
                Edit::RegisterObject(ObjectVersion::Audio(audio(identity, 1))),
                usage(identity, "A", 1, span(2, 6), span(0, 4)),
            ],
        )
        .unwrap();
    let moved = model.commit(base, [move_a(5)]).unwrap();
    let undone = model.undo(moved).unwrap();
    let snapshot = model.checkpoint();
    let depth = model.history_depth();
    assert_eq!(
        model.commit(undone, [move_a(7), move_a(-1)]),
        Err(Error::IncompatibleRange)
    );
    assert_eq!(model.commit(moved, [move_a(10)]), Err(Error::Conflict));
    assert_eq!(
        model.commit(undone, [move_a(5), move_a(0)]),
        Err(Error::NoChange)
    );
    assert_eq!(model.commit(undone, []), Err(Error::NoChange));
    assert_eq!(model.checkpoint(), snapshot);
    assert_eq!(model.history_depth(), depth);
    let redone = model.redo(undone).unwrap();
    assert_eq!(model.query().usage("A").unwrap().target, span(10, 14));
    let back = model.undo(redone).unwrap();
    let branched = model.commit(back, [move_a(9)]).unwrap();
    assert_eq!(model.redo(branched), Err(Error::NoHistory));
    assert_eq!(model.commit(back, [move_a(3)]), Err(Error::Conflict));
    assert_eq!(model.query().usage("A").unwrap().target, span(18, 22));
}

#[test]
fn immutable_versions_survive_undo_and_restore() {
    let mut model = Model::new().unwrap();
    let identity = model.new_object_ref().unwrap().identity();
    let registered = model
        .commit(
            model.revision(),
            [
                Edit::RegisterObject(ObjectVersion::Audio(audio(identity, 1))),
                marker(),
            ],
        )
        .unwrap();
    let undone = model.undo(registered).unwrap();
    assert!(model.query().audio(&audio(identity, 1).key).is_none());
    let mut altered = audio(identity, 1);
    altered.pcm.sample_rate = 44_100;
    assert_eq!(
        model.commit(
            undone,
            [Edit::RegisterObject(ObjectVersion::Audio(altered.clone()))]
        ),
        Err(Error::ImmutableVersion)
    );
    let checkpoint = model.checkpoint();
    assert!(matches!(
        Model::restore(checkpoint.clone()),
        Err(Error::IssuerBusy)
    ));
    drop(model);
    let mut restored = Model::restore(checkpoint).unwrap();
    let current = restored.revision();
    assert_ne!(undone, current);
    assert_eq!(undone.sequence(), current.sequence());
    assert_eq!(restored.redo(undone), Err(Error::Conflict));
    assert_eq!(
        restored.commit(
            current,
            [Edit::RegisterObject(ObjectVersion::Audio(altered))]
        ),
        Err(Error::ImmutableVersion)
    );
    let redone = restored.redo(current).unwrap();
    assert_eq!(
        restored.query().audio(&audio(identity, 1).key),
        Some(&audio(identity, 1))
    );
    assert_ne!(redone, registered);
}

#[test]
fn state_validates_ids_references_and_media_bounds() {
    assert_eq!("".parse::<ObjectRef>(), Err(Error::InvalidId));
    assert_eq!(PropertyRef::new("caption", 0), Err(Error::InvalidId));
    let mut model = Model::new().unwrap();
    let identity = model.new_object_ref().unwrap().identity();
    let rev = model.revision();
    assert_eq!(
        model.commit(rev, [usage(identity, "outside", 1, span(0, 9), span(0, 9))]),
        Err(Error::MissingReference)
    );
    assert_eq!(
        model.commit(
            rev,
            [
                Edit::RegisterObject(ObjectVersion::Audio(audio(identity, 1))),
                usage(identity, "outside", 1, span(0, 9), span(0, 9))
            ]
        ),
        Err(Error::IncompatibleRange)
    );
    assert!(model.query().audio(&audio(identity, 1).key).is_none());
    assert_eq!(
        model.commit(
            rev,
            [
                Edit::RegisterObject(ObjectVersion::Audio(audio(identity, 1))),
                usage(identity, "unequal", 1, span(0, 8), span(0, 1))
            ]
        ),
        Err(Error::IncompatibleRange)
    );
    assert_eq!(
        model.commit(
            rev,
            [
                Edit::RegisterObject(ObjectVersion::Audio(audio(identity, 1))),
                usage(identity, "empty", 1, span(1, 1), span(1, 1))
            ]
        ),
        Err(Error::IncompatibleRange)
    );
    assert_eq!(model.revision(), rev);
}
