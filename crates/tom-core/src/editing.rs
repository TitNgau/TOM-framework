use crate::types::check_id;
use crate::{
    AudioVersion, Description, Error, Model, OpenProperty, OwnedProperty, PromptVersion,
    PropertyVersion, Result, Revision, SemanticRelation, Span, Time, Use, VisualVersion,
};
use crate::{
    history::Changes,
    model::{Catalog, Relation, State},
};
use serde::{Deserialize, Serialize};

/// User-authorized logical edits. Elements of a batch are applied in order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Edit {
    RegisterAudio(AudioVersion),
    RegisterVisual(VisualVersion),
    TrimUse {
        id: String,
        source: Span,
    },
    RegisterProperty(PropertyVersion),
    RegisterOpenProperty(OpenProperty),
    RegisterPrompt(PromptVersion),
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
        self.require(expected)?;
        let mut draft = Draft {
            state: &mut self.inner.state,
            catalog_lengths: self.inner.catalog.lengths(),
            catalog: &mut self.inner.catalog,
            rollback: Some(Changes::default()),
        };
        for edit in edits {
            draft.rollback.as_mut().unwrap().record(draft.state, &edit);
            draft.state.apply(draft.catalog, edit)?;
        }
        if !draft.rollback.as_mut().unwrap().retain_changed(draft.state) {
            return Err(Error::NoChange);
        }
        let revision = expected.next()?;
        let undo = draft.rollback.take().unwrap();
        drop(draft);
        self.inner.undo.push(undo);
        self.inner.redo.clear();
        self.inner.revision = revision;
        Ok(revision)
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
    catalog_lengths: [usize; 6],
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
    fn apply(&mut self, catalog: &mut Catalog, edit: Edit) -> Result<()> {
        match edit {
            Edit::RegisterAudio(version) => {
                check_id(&version.resource)?;
                version.pcm.byte_len()?;
                if catalog.visual(&version.key).is_some()
                    || !self.objects.insert(version.key.clone())
                {
                    return Err(Error::ImmutableVersion);
                }
                match catalog.audio(&version.key) {
                    Some(known) if known != &version => return Err(Error::ImmutableVersion),
                    Some(_) => {}
                    None => catalog.audio.push(version),
                }
            }
            Edit::RegisterVisual(version) => {
                version.validate()?;
                if catalog.audio(&version.key).is_some()
                    || !self.objects.insert(version.key.clone())
                {
                    return Err(Error::ImmutableVersion);
                }
                match catalog.visual(&version.key) {
                    Some(known) if known != &version => return Err(Error::ImmutableVersion),
                    Some(_) => {}
                    None => catalog.visuals.push(version),
                }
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
                    object: usage.object.clone(),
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
            Edit::RegisterPrompt(version) => {
                version.validate()?;
                if !self.prompts.insert(version.key.clone()) {
                    return Err(Error::ImmutableVersion);
                }
                match catalog.prompt(&version.key) {
                    Some(known) if known != &version => return Err(Error::ImmutableVersion),
                    Some(_) => {}
                    None => catalog.prompts.push(version),
                }
            }
            Edit::RegisterOwnedProperty(version) => {
                version.validate()?;
                self.require_endpoint(&version.owner)?;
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
                if !matches!(self.relations.get(&id), Some(Relation::Semantic(_))) {
                    return Err(Error::MissingReference);
                }
                self.relations.remove(&id);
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
