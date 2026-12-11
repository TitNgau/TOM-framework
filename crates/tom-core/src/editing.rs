use crate::computation::{ComputationRecord, ComputationRef};
use crate::types::check_id;
use crate::{
    Description, Domain, Error, IssuerId, Model, ObjectRef, ObjectVersion, OpenProperty,
    OwnedProperty, Placement, PlacementSpec, PropertyVersion, Result, Revision, SemanticRelation,
    Span, Time, Use,
    history::Changes,
    model::{Catalog, Relation, State},
};
use serde::{Deserialize, Serialize};

/// User-authorized logical edits. Elements of a batch are applied in order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Edit {
    RegisterObject(ObjectVersion),
    AdmitObject(ObjectVersion),
    RegisterComputation(Box<ComputationRecord>),
    AdmitComputation(Box<ComputationRecord>),
    PutFact {
        id: String,
        fact: Box<crate::Fact>,
    },
    ReactivateObject(ObjectRef),
    CreateDomain {
        id: String,
        domain: Domain,
    },
    CreatePlacement {
        id: String,
        spec: PlacementSpec,
    },
    ChangePlacement {
        id: String,
        spec: PlacementSpec,
    },
    RemovePlacement {
        id: String,
    },
    SetPlacementSettings {
        id: String,
        settings: crate::PlacementSettings,
    },
    TrimUse {
        id: String,
        source: Span,
    },
    RegisterProperty(PropertyVersion),
    RegisterOpenProperty(OpenProperty),
    RegisterOwnedProperty(OwnedProperty),
    AddRelation {
        id: String,
        relation: SemanticRelation,
    },
    RemoveRelation {
        id: String,
    },
    AddUse {
        id: String,
        usage: Use,
    },
    AddDescription {
        id: String,
        description: Description,
    },
    MoveUse {
        id: String,
        start: Time,
    },
}

impl Model {
    /// Commit a complete batch against the caller's last observed revision.
    pub fn commit(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
    ) -> Result<Revision> {
        self.commit_mode(expected, edits, false, None, || Ok(()))
    }

    pub fn commit_checked(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<Revision> {
        self.commit_mode(expected, edits, false, None, &mut check)
    }

    /// Trusted host ingress for exactly verified public versions, never local issuance.
    pub fn commit_ingress(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
    ) -> Result<Revision> {
        self.commit_mode(expected, edits, true, None, || Ok(()))
    }

    pub fn commit_ingress_checked(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
        check: impl FnMut() -> Result<()>,
    ) -> Result<Revision> {
        self.commit_mode(expected, edits, true, None, check)
    }

    pub(crate) fn commit_mode(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
        ingress: bool,
        scope: Option<crate::ActionLabel>,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<Revision> {
        let (mut draft, generation, changed) =
            self.stage(expected, edits, ingress, scope.is_some(), &mut check)?;
        check()?;
        if !changed {
            return Ok(expected);
        }
        let revision = expected.next()?;
        let event = if let Some(label) = scope {
            let undo = draft.rollback.as_ref().unwrap();
            crate::scoped::verify_scoped_links(draft.state, undo)?;
            draft.state.validate_edit(draft.catalog, generation, undo)?;
            Some(crate::scoped::Event::applied(label, undo, draft.state))
        } else {
            None
        };
        let mut undo = draft.rollback.take().unwrap();
        undo.scope = event;
        drop(draft);
        self.inner.max_generation = generation;
        self.inner.undo.push(undo);
        self.inner.redo.clear();
        self.inner.revision = revision;
        Ok(revision)
    }

    /// Validate against the same authority and discard the tentative changes.
    pub fn verify_edits(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
    ) -> Result<()> {
        let (_draft, _, changed) = self.stage(expected, edits, false, false, &mut || Ok(()))?;
        if changed {
            expected.next()?;
        }
        Ok(())
    }

    fn stage(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
        ingress: bool,
        scoped: bool,
        check: &mut impl FnMut() -> Result<()>,
    ) -> Result<(Draft<'_>, u64, bool)> {
        self.require(expected)?;
        let issuer = self.issuer();
        let mut generation = self.inner.max_generation;
        let mut draft = Draft {
            state: &mut self.inner.state,
            catalog_lengths: self.inner.catalog.lengths(),
            catalog: &mut self.inner.catalog,
            rollback: Some(Changes::default()),
        };
        let mut only_registrations = true;
        let mut saw_edit = false;
        for edit in edits {
            check()?;
            if scoped {
                crate::scoped::allow_edit(draft.state, draft.catalog, &edit)?;
            }
            saw_edit = true;
            only_registrations &= matches!(
                &edit,
                Edit::RegisterObject(_)
                    | Edit::AdmitObject(_)
                    | Edit::RegisterComputation(_)
                    | Edit::AdmitComputation(_)
                    | Edit::PutFact { .. }
            );
            draft.rollback.as_mut().unwrap().record(draft.state, &edit);
            draft
                .state
                .apply(draft.catalog, issuer, &mut generation, edit, ingress)?;
        }
        let changed = draft.rollback.as_mut().unwrap().retain_changed(draft.state);
        if !(changed || only_registrations && saw_edit) {
            return Err(Error::NoChange);
        }
        Ok((draft, generation, changed))
    }

    /// Restore prior content under a new revision identity.
    pub fn undo(&mut self, expected: Revision) -> Result<Revision> {
        self.require(expected)?;
        let revision = expected.next()?;
        let mut changes = self.inner.undo.pop().ok_or(Error::NoHistory)?;
        changes.swap(&mut self.inner.state);
        self.inner.redo.push(changes);
        self.inner.revision = revision;
        Ok(revision)
    }

    /// Restore undone content under a new revision identity.
    pub fn redo(&mut self, expected: Revision) -> Result<Revision> {
        self.require(expected)?;
        let revision = expected.next()?;
        let mut changes = self.inner.redo.pop().ok_or(Error::NoHistory)?;
        changes.swap(&mut self.inner.state);
        self.inner.undo.push(changes);
        self.inner.revision = revision;
        Ok(revision)
    }
}

struct Draft<'a> {
    state: &'a mut State,
    catalog: &'a mut Catalog,
    catalog_lengths: [usize; 5],
    rollback: Option<Changes>,
}

impl Drop for Draft<'_> {
    fn drop(&mut self) {
        if let Some(mut changes) = self.rollback.take() {
            changes.swap(self.state);
            self.catalog.truncate(self.catalog_lengths);
        }
    }
}

impl State {
    fn apply(
        &mut self,
        catalog: &mut Catalog,
        issuer: IssuerId,
        generation: &mut u64,
        edit: Edit,
        ingress: bool,
    ) -> Result<()> {
        let admission = matches!(&edit, Edit::AdmitObject(_) | Edit::AdmitComputation(_));
        if admission && !ingress {
            return Err(Error::ForeignIssuer);
        }
        match edit {
            Edit::RegisterObject(version) | Edit::AdmitObject(version) => {
                let key = *version.key();
                if let Some(known) = catalog.objects.get(&key) {
                    if known != &version {
                        return Err(Error::ImmutableVersion);
                    }
                    if admission {
                        self.objects.insert(key);
                    }
                    return Ok(());
                }
                if (key.identity().issuer() == issuer) == admission {
                    return Err(Error::ForeignIssuer);
                }
                let next = if let Some(previous) = catalog.latest(key.identity()) {
                    if previous.kind() != version.kind() {
                        return Err(Error::ObjectKindMismatch);
                    }
                    if admission {
                        key.version()
                    } else {
                        previous
                            .key()
                            .version()
                            .checked_add(1)
                            .ok_or(Error::Overflow)?
                    }
                } else if admission {
                    key.version()
                } else {
                    1
                };
                if key.version() != next {
                    return Err(Error::VersionSequence);
                }
                version.validate()?;
                if let ObjectVersion::Media(value) = &version {
                    catalog.validate_media_dependencies(value)?;
                }
                if let ObjectVersion::Composite(spec) = &version {
                    for member in &spec.members {
                        self.require_object(&member.object)?;
                    }
                    catalog.validate_composite(spec)?;
                }
                self.objects.insert(key);
                catalog.objects.push(version);
            }
            Edit::RegisterComputation(record) | Edit::AdmitComputation(record) => {
                let key = *record.key();
                if let Some(known) = catalog.computations.get(&key) {
                    if known != record.as_ref() {
                        return Err(Error::ImmutableVersion);
                    }
                    if admission {
                        catalog.validate_computation(&record, Some(self))?;
                        self.computations.insert(key);
                    }
                    return Ok(());
                }
                if (key.0.identity().issuer() == issuer) == admission {
                    return Err(Error::ForeignIssuer);
                }
                let identity = key.0.identity();
                let latest = catalog.computations.last_in(
                    &ComputationRef(identity.at(1)?),
                    &ComputationRef(identity.at(u64::MAX)?),
                );
                if latest
                    .is_some_and(|r| std::mem::discriminant(r) != std::mem::discriminant(&*record))
                {
                    return Err(Error::ObjectKindMismatch);
                }
                if !admission
                    && key.0.version()
                        != latest
                            .map_or(Some(1), |r| r.key().0.version().checked_add(1))
                            .ok_or(Error::Overflow)?
                {
                    return Err(Error::VersionSequence);
                }
                catalog.validate_computation(&record, Some(self))?;
                self.computations.insert(key);
                catalog.computations.push(*record);
            }
            Edit::PutFact { id, fact } => {
                check_id(&id)?;
                if !ingress
                    && (id.starts_with("tom:")
                        || id.starts_with("run:")
                        || matches!(fact.as_ref(), crate::Fact::ResultOrigin { .. }))
                {
                    return Err(Error::ForeignIssuer);
                }
                let relation = Relation::Fact(fact.into());
                if let Some(old) = self.relations.get(&id) {
                    if old == &relation {
                        return Ok(());
                    }
                    return Err(Error::DuplicateRelation);
                }
                self.validate_relation(catalog, &relation)?;
                self.replace_relation(&id, Some(relation));
                match self.relations.get(&id) {
                    Some(Relation::Fact(fact)) => match fact.as_ref() {
                        crate::Fact::Sync { .. } if !self.live_sync(&id) => {
                            return Err(Error::StaleBinding);
                        }
                        crate::Fact::OperationBinding { sync, .. } if !self.live_sync(sync) => {
                            return Err(Error::StaleBinding);
                        }
                        crate::Fact::Annotation {
                            owner: crate::AnnotationOwner::Fact(parent),
                            ..
                        } if !self.relations.contains_key(parent) => {
                            return Err(Error::MissingReference);
                        }
                        _ => {}
                    },
                    _ => unreachable!(),
                }
            }
            Edit::ReactivateObject(key) => {
                let version = catalog.objects.get(&key).ok_or(Error::MissingReference)?;
                if let ObjectVersion::Composite(spec) = version {
                    for member in &spec.members {
                        self.require_object(&member.object)?;
                    }
                }
                self.objects.insert(key);
            }
            Edit::CreateDomain { id, domain } => {
                check_id(&id)?;
                domain.validate()?;
                if self.domains.contains_key(&id) {
                    return Err(Error::DuplicateRelation);
                }
                self.domains.insert(id, domain);
            }
            Edit::CreatePlacement { id, spec } => {
                if self.placements.contains_key(&id) {
                    return Err(Error::DuplicateRelation);
                }
                self.set_placement(catalog, generation, &id, spec)?;
            }
            Edit::ChangePlacement { id, spec } => {
                if self
                    .placements
                    .get(&id)
                    .ok_or(Error::MissingReference)?
                    .spec
                    != spec
                {
                    self.set_placement(catalog, generation, &id, spec)?;
                }
            }
            Edit::SetPlacementSettings { id, settings } => {
                self.validate_placement_settings(catalog, &settings)?;
                self.placements
                    .get_mut(&id)
                    .ok_or(Error::MissingReference)?
                    .settings = settings;
            }
            Edit::RemovePlacement { id } => {
                self.replace_placement(&id, None)
                    .ok_or(Error::MissingReference)?;
            }
            Edit::TrimUse { id, source } => {
                let Some(Relation::Use(usage)) = self.relations.get(&id) else {
                    return Err(Error::MissingReference);
                };
                if source.start() < usage.source.start() || source.end() > usage.source.end() {
                    return Err(Error::IncompatibleRange);
                }
                let target = usage
                    .target
                    .start()
                    .checked_add(source.start().checked_sub(usage.source.start())?)?;
                let trimmed = Relation::Use(Use {
                    object: usage.object,
                    source,
                    target: Span::new(target, target.checked_add(source.length()?)?)?,
                });
                self.validate_relation(catalog, &trimmed)?;
                self.relations.insert(id, trimmed);
            }
            Edit::RegisterOpenProperty(version) => {
                check_id(&version.representation)?;
                check_id(&version.value)?;
                if catalog.property(&version.key).is_some()
                    || catalog.owned_property(&version.key).is_some()
                    || !self.properties.insert(version.key.clone())
                {
                    return Err(Error::ImmutableVersion);
                }
                match catalog.open_property(&version.key) {
                    Some(known) if known != &version => return Err(Error::ImmutableVersion),
                    Some(_) => {}
                    None => catalog.open.push(version),
                }
            }
            Edit::RegisterProperty(version) => {
                check_id(&version.provenance)?;
                if catalog.open_property(&version.key).is_some()
                    || catalog.owned_property(&version.key).is_some()
                    || !self.properties.insert(version.key.clone())
                {
                    return Err(Error::ImmutableVersion);
                }
                match catalog.property(&version.key) {
                    Some(known) if known != &version => return Err(Error::ImmutableVersion),
                    Some(_) => {}
                    None => catalog.properties.push(version),
                }
            }
            Edit::RegisterOwnedProperty(version) => {
                version.validate()?;
                self.require_object(&version.owner)?;
                let key = &version.property.key;
                if catalog.open_property(key).is_some()
                    || catalog.property(key).is_some()
                    || !self.properties.insert(key.clone())
                {
                    return Err(Error::ImmutableVersion);
                }
                match catalog.owned_property(key) {
                    Some(known) if known != &version => return Err(Error::ImmutableVersion),
                    Some(_) => {}
                    None => catalog.owned.push(version),
                }
            }
            Edit::AddRelation { id, relation } => {
                self.add_relation(catalog, id, Relation::Semantic(relation))?
            }
            Edit::RemoveRelation { id } => {
                if !matches!(
                    self.relations.get(&id),
                    Some(Relation::Semantic(_) | Relation::Fact(_))
                ) {
                    return Err(Error::MissingReference);
                }
                self.replace_relation(&id, None);
            }
            Edit::AddUse { id, usage } => self.add_relation(catalog, id, Relation::Use(usage))?,
            Edit::AddDescription { id, description } => {
                self.add_relation(catalog, id, Relation::Description(description))?;
            }
            Edit::MoveUse { id, start } => {
                let Some(Relation::Use(usage)) = self.relations.get(&id) else {
                    return Err(Error::MissingReference);
                };
                let mut moved = usage.clone();
                moved.target = Span::new(start, start.checked_add(usage.source.length()?)?)?;
                let relation = Relation::Use(moved);
                self.validate_relation(catalog, &relation)?;
                self.relations.insert(id, relation);
            }
        }
        Ok(())
    }

    fn set_placement(
        &mut self,
        catalog: &Catalog,
        generation: &mut u64,
        id: &str,
        spec: PlacementSpec,
    ) -> Result<()> {
        check_id(id)?;
        self.validate_placement(catalog, &spec)?;
        let settings = self
            .placements
            .get(id)
            .map(|p| p.settings.clone())
            .unwrap_or_default();
        *generation = generation.checked_add(1).ok_or(Error::Overflow)?;
        self.replace_placement(
            id,
            Some(Placement {
                generation: *generation,
                spec,
                settings,
            }),
        );
        Ok(())
    }

    fn add_relation(&mut self, catalog: &Catalog, id: String, relation: Relation) -> Result<()> {
        check_id(&id)?;
        if self.relations.contains_key(&id) {
            return Err(Error::DuplicateRelation);
        }
        self.validate_relation(catalog, &relation)?;
        self.relations.insert(id, relation);
        Ok(())
    }
}
