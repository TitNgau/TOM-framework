use crate::{HISTORY_RSS_LIMIT, HISTORY_TIME_LIMIT, Result, batches, emit, measured, rss};
use serde_json::json;
use std::{hint::black_box, path::Path, time::Instant};
use tom_core::*;
use tom_local::Project;

fn t(sec: i64) -> Time {
    Time::new(sec, 1).unwrap()
}
fn span(a: i64, b: i64) -> Span {
    Span::new(t(a), t(b)).unwrap()
}
fn audio(i: usize, v: u64) -> AudioVersion {
    AudioVersion {
        key: ObjectRef::new(format!("audio:{i}"), v).unwrap(),
        resource: format!("generated:{i}:{v}"),
        pcm: Pcm {
            sample_rate: 48_000,
            frames: 96_000,
        },
        sha256: [((i as u64 + v) & 255) as u8; 32],
    }
}
fn property(i: usize) -> PropertyRef {
    PropertyRef::new(format!("property:{i}"), 1).unwrap()
}
fn prompt(i: usize) -> PromptRef {
    PromptRef::new(format!("prompt:{i}"), 1).unwrap()
}
fn anchor(i: usize) -> TextAnchor {
    TextAnchor {
        prompt: prompt(i),
        unit: TextUnit::Utf8Scalar,
        start: 0,
        end: 2,
    }
}
fn use_id(i: usize) -> String {
    format!("use:{i}")
}
fn desc_id(i: usize) -> String {
    format!("description:{i}")
}
fn mapping(i: usize) -> String {
    format!("mapping:{i}")
}
fn relation(i: usize, evidence: String) -> SemanticRelation {
    SemanticRelation {
        from: Endpoint::Prompt(prompt(i)),
        to: Endpoint::Object(audio(i, 1).key),
        kind: RelationKind::Mapping(TextMapping {
            anchor: anchor(i),
            span: span(0, 1),
            precision: MappingPrecision::Segment,
        }),
        evidence,
    }
}
fn dataset(scale: usize) -> Vec<Edit> {
    assert!(scale > 0 && scale.is_multiple_of(8));
    let mut items = Vec::with_capacity(scale);
    for i in 0..scale / 8 {
        let a = audio(i, 1);
        let object = a.key.clone();
        items.extend([
            Edit::RegisterAudio(a),
            Edit::RegisterVisual(VisualVersion {
                key: ObjectRef::new(format!("visual:{i}"), 1).unwrap(),
                resource: format!("pure-rgba:{i}"),
                width: 320,
                height: 240,
                boundaries: vec![t(0), t(1)],
                sha256: [0x19; 32],
            }),
            Edit::RegisterPrompt(PromptVersion {
                key: prompt(i),
                text: format!("引用 text {i}"),
                origin: PromptOrigin::Human {
                    author: "generated-fixture".into(),
                },
            }),
            Edit::RegisterProperty(PropertyVersion {
                key: property(i),
                text: "an explicit segment description".into(),
                provenance: "rr-a".into(),
                precision: Precision::Segment,
            }),
            Edit::RegisterOwnedProperty(OwnedProperty {
                owner: Endpoint::Object(object.clone()),
                property: OpenProperty {
                    key: PropertyRef::new(format!("owned:{i}"), 1).unwrap(),
                    representation: "benchmark.length".into(),
                    value: "2".into(),
                },
            }),
            Edit::AddUse {
                id: use_id(i),
                usage: Use {
                    object: object.clone(),
                    source: span(0, 1),
                    target: span(2, 3),
                },
            },
            Edit::AddDescription {
                id: desc_id(i),
                description: Description {
                    object: object.clone(),
                    property: property(i),
                    scope: DescriptionScope::Exact(span(0, 1)),
                },
            },
            Edit::AddRelation {
                id: mapping(i),
                relation: relation(i, "deterministic mapping".into()),
            },
        ]);
    }
    items
}

fn make(scale: usize) -> Result<Model> {
    let mut model = Model::new()?;
    model.commit(model.revision(), dataset(scale))?;
    Ok(model)
}
fn count(model: &Model, scale: usize) {
    let q = model.query();
    assert_eq!(q.prompts().count(), scale / 8);
    assert_eq!(q.owned_properties().count(), scale / 8);
    assert_eq!(q.semantic_relations().count(), scale / 8);
    assert_eq!(q.usage(&use_id(0)).unwrap().target, span(2, 3));
    assert_eq!(
        q.project_prompt(
            &mapping(0),
            &prompt(0),
            &use_id(0),
            MappingPrecision::Segment
        )
        .unwrap(),
        Some((span(0, 1), span(2, 3)))
    );
}
pub fn core(scale: usize) -> Result<()> {
    for round in 1..=3 {
        let (items, preparation) = measured(|| Ok(dataset(scale)))?;
        let mut model = Model::new()?;
        let before = rss();
        let (_, elapsed) = measured(|| Ok(model.commit(model.revision(), items)?))?;
        count(&model, scale);
        emit(
            "01-core",
            "batch-foundation",
            scale,
            vec![elapsed],
            scale,
            json!({"round":round,"preparation_ns":preparation,
            "rss_before":before,"rss_after":rss(),"correct":true,"per_kind":scale/8,
            "kinds":["audio","visual","prompt","property","owned-property","use","description","mapping"]}),
        );
        if round != 3 {
            continue;
        }
        let q = model.query();
        let rows = scale / 8;
        let lookups = (0..rows)
            .step_by((rows / 256).max(1))
            .map(|i| {
                (
                    i,
                    audio(i, 1).key,
                    prompt(i),
                    property(i),
                    mapping(i),
                    use_id(i),
                    desc_id(i),
                    anchor(i),
                )
            })
            .collect::<Vec<_>>();
        let at = |i: usize| &lookups[i % lookups.len()];
        let query = |name: &str, count: usize, f: &mut dyn FnMut(usize)| {
            let data = batches(3, count, f);
            emit(
                "03-query",
                name,
                scale,
                data,
                count * 3,
                json!({"checks":true,"batch":count}),
            );
        };
        query("audio-by-id", 20_000, &mut |i| {
            assert_eq!(q.audio(black_box(&at(i).1)).unwrap().pcm.frames, 96_000)
        });
        query("prompt-by-id", 20_000, &mut |i| {
            assert!(
                q.prompt(black_box(&at(i).2))
                    .unwrap()
                    .text
                    .starts_with("引用")
            )
        });
        query("property-by-id", 20_000, &mut |i| {
            assert!(q.property(black_box(&at(i).3)).is_some())
        });
        query("related-semantic-scan", 128, &mut |i| {
            let target = &at(i).1;
            let hits = q
                .semantic_relations()
                .filter(|(_, relation)| matches!(&relation.to,Endpoint::Object(key) if key==target))
                .count();
            assert_eq!(hits, 1);
        });
        query("text-anchor", 8_000, &mut |i| {
            assert_eq!(q.text(black_box(&at(i).7)).unwrap(), "引用")
        });
        let expected = Some((span(0, 1), span(2, 3)));
        query("prompt-media-projection", 8_000, &mut |i| {
            let x = at(i);
            assert_eq!(
                q.project_prompt(&x.4, &x.2, &x.5, MappingPrecision::Segment)
                    .unwrap(),
                expected
            );
        });
        query("description-lookup-and-projection", 8_000, &mut |i| {
            let x = at(i);
            assert_eq!(
                q.project(&x.6, &x.5).unwrap().unwrap().target_overlap,
                span(2, 3)
            );
        });
        assert_eq!(q.revision(), model.revision());
    }
    Ok(())
}

fn operation(i: usize) -> Vec<Edit> {
    match i % 4 {
        0 => vec![Edit::MoveUse {
            id: use_id(0),
            start: t(3 + i as i64),
        }],
        1 => vec![Edit::AddDescription {
            id: format!("added:{i}"),
            description: Description {
                object: audio(0, 1).key,
                property: property(0),
                scope: DescriptionScope::Exact(span(0, 1)),
            },
        }],
        2 => vec![
            Edit::RemoveRelation { id: mapping(0) },
            Edit::AddRelation {
                id: mapping(0),
                relation: relation(0, format!("verified:{i}")),
            },
        ],
        _ => vec![Edit::RegisterAudio(audio(0, i as u64 + 2))],
    }
}
fn verify_at(query: Query<'_>, steps: usize, planned: usize) {
    let position = (0..steps)
        .rev()
        .find(|i| i % 4 == 0)
        .map_or(2, |i| 3 + i as i64);
    assert_eq!(query.usage(&use_id(0)).unwrap().target.start(), t(position));
    for i in (1..planned).step_by(4) {
        assert_eq!(
            query.description(&format!("added:{i}")).map(|d| &d.scope),
            (i < steps).then_some(&DescriptionScope::Exact(span(0, 1)))
        );
    }
    for i in (3..planned).step_by(4) {
        assert_eq!(
            query.audio(&audio(0, i as u64 + 2).key).is_some(),
            i < steps
        );
    }
    let expected = (2..steps).step_by(4).next_back().map_or_else(
        || "deterministic mapping".into(),
        |i| format!("verified:{i}"),
    );
    assert!(
        query
            .semantic_relations()
            .any(|(id, rel)| id == "mapping:0" && rel.evidence == expected)
    );
}

fn verify_edit(model: &Model, steps: usize) {
    let query = model.query();
    assert_eq!(query.semantic_relations().count(), query.prompts().count());
    verify_at(query, steps, steps);
}

pub fn history(scale: usize) -> Result<()> {
    for round in 1..=3 {
        let mut model = make(scale)?;
        let before = rss();
        let start = Instant::now();
        let mut times = Vec::with_capacity(100);
        let mut milestones = Vec::new();
        let mut stopped = None;
        for i in 0usize..100 {
            if i.is_multiple_of(5) {
                if rss() > HISTORY_RSS_LIMIT {
                    stopped = Some("history reached 384 MiB soft RSS budget");
                    break;
                }
                if start.elapsed() > HISTORY_TIME_LIMIT {
                    stopped = Some("history reached 25 s wall budget");
                    break;
                }
            }
            let edit = operation(i);
            let (_, elapsed) = measured(|| Ok(model.commit(model.revision(), edit)?))?;
            times.push(elapsed);
            if [1, 5, 15, 50, 100].contains(&(i + 1)) {
                milestones.push(
                    json!({"edits":i+1,"rss_bytes":rss(),"undo_depth":model.history_depth().0}),
                );
            }
        }
        assert!(!times.is_empty());
        verify_edit(&model, times.len());
        assert_eq!(model.history_depth(), (times.len() + 1, 0));
        let grown = rss();
        emit(
            "02-editing",
            "single-small-transaction",
            scale,
            vec![times[0]],
            1,
            json!({"round":round,"correct":true,"rss_before":before}),
        );
        emit(
            "02-editing",
            "independent-transactions",
            scale,
            times.clone(),
            times.len(),
            json!({"round":round,"correct":true,"target_operations":100,"actual_operations":times.len(),"stopped":stopped,
                "undo_depth":model.history_depth().0,"rss_before":before,"rss_after":grown,"setup_excluded":true,
                "milestones":milestones}),
        );
        let (_, undo) = measured(|| Ok(model.undo(model.revision())?))?;
        let (_, redo) = measured(|| Ok(model.redo(model.revision())?))?;
        verify_edit(&model, times.len());
        assert_eq!(model.history_depth(), (times.len() + 1, 0));
        emit(
            "02-editing",
            "undo",
            scale,
            vec![undo],
            1,
            json!({"round":round,"correct":true}),
        );
        let steps = times.len();
        for i in (0..steps).rev() {
            model.undo(model.revision())?;
            verify_at(model.query(), i, steps);
        }
        model.undo(model.revision())?;
        assert_eq!(model.query().prompts().count(), 0);
        assert!(model.query().usage(&use_id(0)).is_none());
        model.redo(model.revision())?;
        verify_at(model.query(), 0, steps);
        for i in 1..=steps {
            model.redo(model.revision())?;
            verify_at(model.query(), i, steps);
        }
        assert_eq!(model.history_depth(), (steps + 1, 0));
        emit(
            "02-editing",
            "complete-history-walk",
            scale,
            vec![],
            2 * (steps + 1),
            json!({"round":round,"correct":true,"undo_checked":steps+1,"redo_checked":steps+1}),
        );
        emit(
            "02-editing",
            "redo",
            scale,
            vec![redo],
            1,
            json!({"round":round,"correct":true}),
        );
        if stopped.is_some() {
            break;
        }
    }
    Ok(())
}

pub fn history_batch(scale: usize, steps: usize, round: usize) -> Result<()> {
    let mut model = make(scale)?;
    let batch = (0..steps).flat_map(operation).collect::<Vec<_>>();
    let before = rss();
    let (_, elapsed) = measured(|| Ok(model.commit(model.revision(), batch)?))?;
    verify_edit(&model, steps);
    assert_eq!(model.history_depth(), (2, 0));
    emit(
        "02-editing",
        "equivalent-batch",
        scale,
        vec![elapsed],
        steps,
        json!({"round":round,"correct":true,"operation_groups":steps,
            "undo_depth":model.history_depth().0,"rss_before":before,"rss_after":rss()}),
    );
    Ok(())
}

pub fn persistence(scale: usize, work: &Path, round: usize, full: bool) -> Result<()> {
    let path = work.join(format!("rr-a-{scale}-{round}"));
    let mut project = Project::create_compact(&path)?;
    project.commit(project.query().revision(), dataset(scale))?;
    let state_file = path.join("state.json");
    let record = |name: &str, elapsed: u64, before: u64, project: &Project| -> Result<()> {
        emit(
            "08-persistence",
            name,
            scale,
            vec![elapsed],
            1,
            json!({
                "round":round,"bytes":state_file.metadata()?.len(),"undo_depth":project.history_depth().0,
                "rss_before":before,"rss_after":rss(),"correct":true}),
        );
        Ok(())
    };
    let before = rss();
    let (_, elapsed) = measured(|| Ok(project.save()?))?;
    record("first-save", elapsed, before, &project)?;
    let size0 = state_file.metadata()?.len();
    project.commit(project.query().revision(), operation(0))?;
    let before = rss();
    let (_, elapsed) = measured(|| Ok(project.save()?))?;
    record("resave-after-one-edit", elapsed, before, &project)?;
    assert!(state_file.metadata()?.len() > size0);
    let wanted = if full {
        100
    } else if scale >= 100_000 {
        5
    } else {
        20
    };
    for i in 1..wanted {
        if rss() >= HISTORY_RSS_LIMIT {
            break;
        }
        project.commit(project.query().revision(), operation(i))?;
    }
    let history = project.history_depth().0;
    let before = rss();
    let (_, elapsed) = measured(|| Ok(project.save()?))?;
    record("save-with-undo-history", elapsed, before, &project)?;
    drop(project);
    let before = rss();
    let ((mut reopened, timing), elapsed) = measured(|| Ok(Project::open_profiled(&path)?))?;
    assert_eq!(reopened.history_depth().0, history);
    assert_eq!(reopened.query().prompts().count(), scale / 8);
    assert!(reopened.query().audio(&audio(0, 1).key).is_some());
    if history >= 3 {
        assert!(reopened.query().description("added:1").is_some());
    }
    let position = reopened.query().usage(&use_id(0)).unwrap().target;
    reopened.undo(reopened.query().revision())?;
    reopened.redo(reopened.query().revision())?;
    assert_eq!(reopened.query().usage(&use_id(0)).unwrap().target, position);
    record("reopen-and-validate", elapsed, before, &reopened)?;
    emit(
        "08-persistence",
        "open-phases",
        scale,
        vec![],
        0,
        json!({"round":round,
        "read_ns":crate::ns(timing.read),"envelope_parse_ns":crate::ns(timing.envelope_parse),
        "checksum_ns":crate::ns(timing.checksum),"payload_parse_ns":crate::ns(timing.payload_parse),
        "bindings_validation_ns":crate::ns(timing.bindings_validation),
        "current_validation_ns":crate::ns(timing.model.current_validation),
        "history_reconstruction_and_validation_ns":crate::ns(timing.model.history_validation),
        "writer_session_ns":crate::ns(timing.model.writer_session)}),
    );
    if full {
        assert_eq!(history, 101);
        let steps = history - 1;
        verify_at(reopened.query(), steps, steps);
        for i in (0..steps).rev() {
            reopened.undo(reopened.query().revision())?;
            verify_at(reopened.query(), i, steps);
        }
        reopened.undo(reopened.query().revision())?;
        assert_eq!(reopened.query().prompts().count(), 0);
        assert!(reopened.query().usage(&use_id(0)).is_none());
        reopened.redo(reopened.query().revision())?;
        verify_at(reopened.query(), 0, steps);
        for i in 1..=steps {
            reopened.redo(reopened.query().revision())?;
            verify_at(reopened.query(), i, steps);
        }
        assert_eq!(reopened.history_depth(), (history, 0));
        emit(
            "08-persistence",
            "reopened-complete-history-walk",
            scale,
            vec![],
            2 * history,
            json!({"correct":true,"undo_checked":history,"redo_checked":history}),
        );
    }
    Ok(())
}
