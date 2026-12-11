// Minimal regression supplied in the independent general.1 review.
use tom_core::{
    ActionLabel, Domain, Edit, Model, ObjectVersion, PlacementSpec, Position, TextOrigin,
    TextVersion,
};

#[test]
fn consecutive_scoped_undo_after_dependent_creation() {
    let mut model = Model::new().unwrap();
    let text = model.new_object_ref().unwrap();
    model
        .commit(
            model.revision(),
            [Edit::CreateDomain {
                id: "doc".into(),
                domain: Domain::Document,
            }],
        )
        .unwrap();
    let label = |action: &str| ActionLabel {
        scope: "editor".into(),
        action: action.into(),
    };
    model
        .commit_scoped(
            model.revision(),
            label("A"),
            vec![Edit::RegisterObject(ObjectVersion::Text(
                TextVersion::new(
                    text,
                    "T",
                    TextOrigin::Human {
                        author: "review".into(),
                    },
                )
                .unwrap(),
            ))],
        )
        .unwrap();
    model
        .commit_scoped(
            model.revision(),
            label("B"),
            vec![Edit::CreatePlacement {
                id: "P".into(),
                spec: PlacementSpec {
                    object: text,
                    domain: "doc".into(),
                    source: None,
                    position: Position::Order(0),
                },
            }],
        )
        .unwrap();
    model.undo_in_scope(model.revision(), "editor").unwrap(); // removes P
    // No other scope or live dependency remains. Expected ordinary LIFO undo.
    model.undo_in_scope(model.revision(), "editor").unwrap();
}

#[test]
fn configuration_dependency_survives_only_while_effective() {
    use tom_core::{
        PlacementSettings,
        computation::{
            Body, Compare, ComputationRecord, ComputationRef, Configuration, Definition,
            Implementation, Port, StateContract,
        },
    };

    let mut model = Model::new().unwrap();
    let text = model.new_object_ref().unwrap();
    let definition = ComputationRef(model.new_object_ref().unwrap());
    let configuration = ComputationRef(model.new_object_ref().unwrap());
    let text = TextVersion::new(text, "configured text", TextOrigin::Unspecified).unwrap();
    let placement = PlacementSpec {
        object: text.key,
        domain: "doc".into(),
        source: None,
        position: Position::Order(0),
    };
    model
        .commit(
            model.revision(),
            [
                Edit::CreateDomain {
                    id: "doc".into(),
                    domain: Domain::Document,
                },
                Edit::RegisterObject(ObjectVersion::Text(text)),
                Edit::RegisterComputation(Box::new(ComputationRecord::Definition(Definition {
                    key: definition,
                    inputs: [("in".into(), Port::UnicodeScalars)].into(),
                    outputs: [("out".into(), Port::UnicodeScalars)].into(),
                    parameters: Default::default(),
                    resources: vec![],
                    body: Body::Implementation(Implementation {
                        id: "fixture.text".into(),
                        version: "1".into(),
                        artifact: None,
                    }),
                    state: StateContract::Stateless,
                    compare: Compare::Exact,
                    bytes: 4096,
                }))),
                Edit::CreatePlacement {
                    id: "P".into(),
                    spec: placement,
                },
            ],
        )
        .unwrap();
    let label = |scope: &str, action: &str| ActionLabel {
        scope: scope.into(),
        action: action.into(),
    };
    let attach_config = || Edit::SetPlacementSettings {
        id: "P".into(),
        settings: PlacementSettings {
            computation: Some(configuration),
            parameters: Default::default(),
        },
    };
    model
        .commit_scoped(
            model.revision(),
            label("editor", "configuration"),
            vec![Edit::RegisterComputation(Box::new(
                ComputationRecord::Configuration(Configuration {
                    key: configuration,
                    definition,
                    parameters: Default::default(),
                    resources: vec![],
                }),
            ))],
        )
        .unwrap();
    model
        .commit_scoped(
            model.revision(),
            label("independent", "attached"),
            vec![attach_config()],
        )
        .unwrap();
    assert!(matches!(
        model.undo_in_scope(model.revision(), "editor"),
        Err(tom_core::Error::HistoryConflict)
    ));
    model
        .undo_in_scope(model.revision(), "independent")
        .unwrap();
    model.undo_in_scope(model.revision(), "editor").unwrap();
    assert!(model.query().computation(configuration).is_none());
    let checkpoint = model.checkpoint();
    drop(model);

    let mut model = Model::restore(checkpoint).unwrap();
    model.redo_in_scope(model.revision(), "editor").unwrap();
    model
        .redo_in_scope(model.revision(), "independent")
        .unwrap();
    assert_eq!(
        model.query().placement("P").unwrap().settings.computation,
        Some(configuration)
    );
    assert!(model.query().computation(configuration).is_some());
}
