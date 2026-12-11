//! Scoped compensation uses the same authority deltas as global history.
use crate::{
    AnnotationOwner, Edit, Error, Fact, Model, ObjectRef, ObjectVersion, Placement, Result,
    Revision,
    computation::{ComputationRecord, ComputationRef},
    history::Changes,
    model::{Catalog, Relation, State},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionLabel {
    pub scope: String,
    pub action: String,
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
impl ActionLabel {
    fn validate(&self) -> Result<()> {
        if label(&self.scope) && label(&self.action) {
            Ok(())
        } else {
            Err(Error::InvalidId)
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
enum Kind {
    Apply,
    Undo,
    Redo,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Event {
    label: ActionLabel,
    kind: Kind,
    // Legacy shape in project 1.2. New entries capture presence or absence for every write.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    after: BTreeMap<String, Placement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    post: Option<Box<Changes>>,
}

impl Event {
    pub(crate) fn applied(label: ActionLabel, before: &Changes, state: &State) -> Self {
        Self {
            label,
            kind: Kind::Apply,
            after: BTreeMap::new(),
            post: Some(Box::new(before.capture(state))),
        }
    }

    pub(crate) fn validate(&self, changes: &Changes) -> Result<()> {
        self.label.validate()?;
        let count = changes.placements.len()
            + changes.relations.len()
            + changes.objects.len()
            + changes.computations.len();
        if !(1..=64).contains(&count)
            || !changes.domains.is_empty()
            || !changes.properties.is_empty()
        {
            return Err(Error::InvalidCheckpoint);
        }
        match &self.post {
            Some(post)
                if self.after.is_empty() && post.scope.is_none() && post.has_same_keys(changes) =>
            {
                Ok(())
            }
            None if self.after.keys().eq(changes.placements.keys())
                && count == self.after.len()
                && changes.placements.values().all(Option::is_some) =>
            {
                Ok(())
            }
            _ => Err(Error::InvalidCheckpoint),
        }
    }

    fn records_after(&self, delta: &Changes) -> bool {
        if let Some(post) = &self.post {
            post.same_values(delta)
        } else {
            self.after.len() == delta.placements.len()
                && delta.placements.iter().all(|(id, value)| {
                    self.after
                        .get(id)
                        .is_some_and(|after| value.as_ref() == Some(after))
                })
        }
    }

    fn matches(&self, delta: &Changes, state: &State) -> bool {
        if let Some(post) = &self.post {
            **post == delta.capture(state)
        } else {
            self.after
                .iter()
                .all(|(id, value)| state.placements.get(id) == Some(value))
        }
    }
}

pub(crate) fn allow_edit(state: &State, catalog: &Catalog, edit: &Edit) -> Result<()> {
    let authored = |id: &str| !id.starts_with("tom:") && !id.starts_with("run:");
    let supported_fact =
        |fact: &Fact| matches!(fact, Fact::ContentMap(_) | Fact::Association { .. });
    let allowed = match edit {
        Edit::CreatePlacement { .. } => true,
        Edit::ChangePlacement { id, spec } => state
            .placements
            .get(id)
            .is_some_and(|p| p.spec.domain == spec.domain),
        Edit::SetPlacementSettings { id, .. } | Edit::RemovePlacement { id } => {
            state.placements.contains_key(id)
        }
        Edit::RegisterObject(ObjectVersion::Text(_)) => true,
        Edit::ReactivateObject(key) => catalog.text(key).is_some(),
        Edit::RegisterComputation(record) => {
            matches!(record.as_ref(), ComputationRecord::Configuration(_))
        }
        Edit::PutFact { id, fact } => authored(id) && supported_fact(fact),
        Edit::AddRelation { id, .. } => authored(id),
        Edit::RemoveRelation { id } => {
            authored(id)
                && state.relations.get(id).is_some_and(|old| match old {
                    Relation::Semantic(_) => true,
                    Relation::Fact(fact) => supported_fact(fact),
                    _ => false,
                })
        }
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(Error::HistoryConflict)
    }
}

/// Do not remove a live fact that another rule still names. Pin staleness
/// caused by changing or deleting a placement remains an ordinary state.
pub(crate) fn verify_scoped_links(state: &State, changes: &Changes) -> Result<()> {
    let removed = changes
        .relations
        .keys()
        .filter(|id| !state.relations.contains_key(*id))
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if !removed.is_empty()
        && state
            .relations
            .values()
            .any(|relation| fact_reference(relation).is_some_and(|id| removed.contains(id)))
    {
        return Err(Error::HistoryConflict);
    }
    Ok(())
}

impl Model {
    /// Atomically commit a confirmed editor action against the observed authority.
    pub fn commit_scoped(
        &mut self,
        expected: Revision,
        label: ActionLabel,
        edits: Vec<Edit>,
    ) -> Result<Revision> {
        self.require(expected)?;
        label.validate()?;
        if edits.is_empty() || edits.len() > 64 {
            return Err(Error::ResourceLimit);
        }
        if self.inner.undo.iter().chain(&self.inner.redo).any(|entry| {
            entry
                .scope
                .as_ref()
                .is_some_and(|event| event.label == label)
        }) {
            return Err(Error::HistoryConflict);
        }
        self.commit_mode(expected, edits, false, Some(label), || Ok(()))
    }

    pub fn undo_in_scope(
        &mut self,
        expected: Revision,
        scope: &str,
    ) -> Result<(Revision, ActionLabel)> {
        self.compensate(expected, scope, Kind::Undo)
    }
    pub fn redo_in_scope(
        &mut self,
        expected: Revision,
        scope: &str,
    ) -> Result<(Revision, ActionLabel)> {
        self.compensate(expected, scope, Kind::Redo)
    }

    fn compensate(
        &mut self,
        expected: Revision,
        scope: &str,
        kind: Kind,
    ) -> Result<(Revision, ActionLabel)> {
        self.require(expected)?;
        if !label(scope) {
            return Err(Error::InvalidId);
        }
        let mut considered = BTreeSet::new();
        let mut selected = None;
        for (index, entry) in self.inner.undo.iter().enumerate().rev() {
            let Some(event) = &entry.scope else {
                continue;
            };
            if event.label.scope != scope || !considered.insert(event.label.action.as_str()) {
                continue;
            }
            if kind == Kind::Redo && event.kind == Kind::Apply {
                break;
            }
            if (kind == Kind::Redo) == (event.kind == Kind::Undo) {
                selected = Some((index, entry, event));
                break;
            }
        }
        let (index, entry, event) = selected.ok_or(Error::NoHistory)?;
        let state = &self.inner.state;
        if !event.matches(entry, state) {
            return Err(Error::HistoryConflict);
        }
        let current = entry.capture(state);
        let dependencies = Dependencies::collect(state, entry, &current);
        if dependencies.conflicts_with_later(scope, state, entry, &self.inner.undo[index + 1..]) {
            return Err(Error::HistoryConflict);
        }

        let revision = expected.next()?;
        let label = event.label.clone();
        let mut reverse = entry.clone();
        reverse.swap(&mut self.inner.state);
        let state = &self.inner.state;
        if verify_scoped_links(state, &reverse).is_err()
            || state
                .validate_edit(&self.inner.catalog, self.inner.max_generation, &reverse)
                .is_err()
        {
            reverse.swap(&mut self.inner.state);
            return Err(Error::HistoryConflict);
        }
        reverse.scope = Some(Event {
            label: label.clone(),
            kind,
            after: BTreeMap::new(),
            post: Some(Box::new(reverse.capture(state))),
        });
        self.inner.undo.push(reverse);
        self.inner.redo.clear();
        self.inner.revision = revision;
        Ok((revision, label))
    }
}

#[derive(Default)]
struct Dependencies {
    placements: BTreeSet<String>,
    facts: BTreeSet<String>,
    objects: BTreeSet<ObjectRef>,
    computations: BTreeSet<ComputationRef>,
}

impl Dependencies {
    fn collect(state: &State, prior: &Changes, current: &Changes) -> Self {
        let mut deps = Self {
            placements: prior.placements.keys().cloned().collect(),
            facts: prior.relations.keys().cloned().collect(),
            objects: prior.objects.keys().copied().collect(),
            computations: prior.computations.keys().copied().collect(),
        };
        for p in prior
            .placements
            .values()
            .chain(current.placements.values())
            .flatten()
        {
            deps.objects.insert(p.spec.object);
            deps.computations.extend(p.settings.computation);
        }
        for relation in prior
            .relations
            .values()
            .chain(current.relations.values())
            .flatten()
        {
            let (o, c) = targets(relation);
            deps.objects.extend(o);
            deps.computations.extend(c);
        }
        // A handoff via a Sync couples the pinned placements and the map it names.
        for (id, relation) in &state.relations {
            if let Some((left, right, map)) = sync_endpoints(relation)
                && (prior.placements.contains_key(left)
                    || prior.placements.contains_key(right)
                    || map.is_some_and(|name| prior.relations.contains_key(name)))
            {
                deps.placements.extend([left.to_owned(), right.to_owned()]);
                deps.facts.insert(id.clone());
                deps.facts.extend(map.map(str::to_owned));
            }
        }
        deps
    }

    fn conflicts_with_later(
        &self,
        scope: &str,
        state: &State,
        prior: &Changes,
        suffix: &[Changes],
    ) -> bool {
        // Only cancel inverse transitions within the suffix. An Undo without its
        // matching Apply/Redo here still changes the state relative to the selected event.
        let mut effective: BTreeMap<(&str, &str), Vec<(&Event, &Changes)>> = BTreeMap::new();
        for later in suffix {
            let Some(event) = &later.scope else {
                if self.conflicts(scope, state, prior, later) {
                    return true;
                }
                continue;
            };
            let transitions = effective
                .entry((&event.label.scope, &event.label.action))
                .or_default();
            let inverse = transitions.last().is_some_and(|(previous, before)| {
                matches!(
                    (previous.kind, event.kind),
                    (Kind::Apply | Kind::Redo, Kind::Undo) | (Kind::Undo, Kind::Redo)
                ) && previous.records_after(later)
                    && event.records_after(before)
            });
            if inverse {
                transitions.pop();
            } else {
                transitions.push((event, later));
            }
        }
        effective
            .values()
            .flatten()
            .any(|(_, later)| self.conflicts(scope, state, prior, later))
    }

    fn conflicts(&self, scope: &str, state: &State, prior: &Changes, later: &Changes) -> bool {
        let other = later
            .scope
            .as_ref()
            .is_none_or(|event| event.label.scope != scope);
        later.placements.iter().any(|(id, before)| {
            (self.placements.contains(id) && (other || !prior.placements.contains_key(id)))
                || ((other || !prior.placements.contains_key(id))
                    && before
                        .iter()
                        .chain(state.placements.get(id))
                        .any(|placement| {
                            prior.objects.contains_key(&placement.spec.object)
                                || placement
                                    .settings
                                    .computation
                                    .is_some_and(|key| prior.computations.contains_key(&key))
                        }))
        }) || later.objects.keys().any(|key| {
            (self.objects.contains(key) && (other || !prior.objects.contains_key(key)))
                || (other
                    && prior
                        .objects
                        .keys()
                        .any(|target| target.identity() == key.identity()))
        }) || later.computations.keys().any(|key| {
            (self.computations.contains(key) && (other || !prior.computations.contains_key(key)))
                || (other
                    && prior
                        .computations
                        .keys()
                        .any(|target| target.0.identity() == key.0.identity()))
        }) || later.relations.iter().any(|(id, before)| {
            let independent = other || !prior.relations.contains_key(id);
            independent
                && (self.facts.contains(id)
                    || before
                        .iter()
                        .chain(state.relations.get(id))
                        .any(|relation| {
                            let (objects, computations) = targets(relation);
                            sync_endpoints(relation).is_some_and(|(a, b, _)| {
                                self.placements.contains(a) || self.placements.contains(b)
                            }) || fact_reference(relation).is_some_and(|id| self.facts.contains(id))
                                || objects.iter().any(|key| prior.objects.contains_key(key))
                                || computations
                                    .iter()
                                    .any(|key| prior.computations.contains_key(key))
                        }))
        })
    }
}

fn sync_endpoints(relation: &Relation) -> Option<(&str, &str, Option<&str>)> {
    let Relation::Fact(fact) = relation else {
        return None;
    };
    match fact.as_ref() {
        Fact::Sync {
            left, right, map, ..
        } => Some((&left.id, &right.id, map.as_deref())),
        _ => None,
    }
}

fn fact_reference(relation: &Relation) -> Option<&str> {
    let Relation::Fact(fact) = relation else {
        return None;
    };
    match fact.as_ref() {
        Fact::Sync { map, .. } => map.as_deref(),
        Fact::OperationBinding { sync, .. } => Some(sync),
        Fact::Annotation {
            owner: AnnotationOwner::Fact(id),
            ..
        } => Some(id),
        _ => None,
    }
}

fn targets(relation: &Relation) -> (Vec<ObjectRef>, Vec<ComputationRef>) {
    use crate::Endpoint;
    let mut objects = Vec::new();
    let mut computations = Vec::new();
    match relation {
        Relation::Fact(fact) => match fact.as_ref() {
            Fact::ContentMap(map) => objects.extend([map.source.object, map.target.object]),
            Fact::Association { ends, .. } => objects.extend(ends.iter().map(|end| end.object)),
            Fact::Provenance {
                inputs, outputs, ..
            } => objects.extend(inputs.iter().chain(outputs).map(|end| end.object)),
            Fact::Annotation {
                owner: AnnotationOwner::Object(key),
                ..
            } => objects.push(*key),
            Fact::Annotation {
                owner: AnnotationOwner::Computation(key),
                ..
            } => computations.push(*key),
            Fact::ComputationAssociation { ends, .. } => computations.extend(ends),
            Fact::ResultOrigin {
                result,
                inputs,
                definition,
                configuration,
                usage,
                ..
            } => {
                objects.push(*result);
                objects.extend(inputs);
                computations.extend([*definition, *configuration]);
                computations.extend(usage);
            }
            _ => {}
        },
        Relation::Semantic(relation) => {
            for endpoint in [&relation.from, &relation.to] {
                if let Endpoint::Object(key) = endpoint {
                    objects.push(*key);
                }
            }
        }
        Relation::Use(value) => objects.push(value.object),
        Relation::Description(value) => objects.push(value.object),
    }
    (objects, computations)
}
