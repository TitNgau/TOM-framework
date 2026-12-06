use crate::model::Relation;
use crate::{
    AudioVersion, Checkpoint, Description, DescriptionScope, Endpoint, Error, MappingPrecision,
    ObjectRef, OpenProperty, OwnedProperty, PromptRef, PromptVersion, PropertyRef, PropertyVersion,
    RelationKind, Result, Revision, SemanticRelation, Span, TextAnchor, Use, VisualVersion,
};
use serde::Serialize;

/// Read-only view pinned by a shared borrow to one authority revision.
pub struct Query<'a> {
    pub(crate) inner: &'a Checkpoint,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Projection<'a> {
    pub revision: Revision,
    pub description: &'a Description,
    pub property: &'a PropertyVersion,
    pub source_overlap: Span,
    pub target_overlap: Span,
}

impl<'a> Query<'a> {
    pub fn revision(&self) -> Revision {
        self.inner.revision
    }

    pub fn audio(&self, key: &ObjectRef) -> Option<&'a AudioVersion> {
        if !self.inner.state.objects.contains(key) {
            return None;
        }
        self.inner.catalog.audio(key)
    }

    pub fn visual(&self, key: &ObjectRef) -> Option<&'a VisualVersion> {
        self.inner
            .state
            .objects
            .contains(key)
            .then(|| self.inner.catalog.visual(key))
            .flatten()
    }

    pub fn property(&self, key: &PropertyRef) -> Option<&'a PropertyVersion> {
        if !self.inner.state.properties.contains(key) {
            return None;
        }
        self.inner.catalog.property(key)
    }

    pub fn open_properties(&self) -> impl Iterator<Item = &'a OpenProperty> {
        self.inner
            .catalog
            .open
            .iter()
            .filter(|p| self.inner.state.properties.contains(&p.key))
    }

    pub fn prompt(&self, key: &PromptRef) -> Option<&'a PromptVersion> {
        self.inner
            .state
            .prompts
            .contains(key)
            .then(|| self.inner.catalog.prompt(key))
            .flatten()
    }

    pub fn prompts(&self) -> impl Iterator<Item = &'a PromptVersion> {
        self.inner
            .catalog
            .prompts
            .iter()
            .filter(|p| self.inner.state.prompts.contains(&p.key))
    }

    pub fn owned_properties(&self) -> impl Iterator<Item = &'a OwnedProperty> {
        self.inner
            .catalog
            .owned
            .iter()
            .filter(|p| self.inner.state.properties.contains(&p.property.key))
    }

    pub fn semantic_relations(&self) -> impl Iterator<Item = (&'a str, &'a SemanticRelation)> {
        self.inner
            .state
            .relations
            .iter()
            .filter_map(|(id, r)| match r {
                Relation::Semantic(r) => Some((id.as_str(), r)),
                _ => None,
            })
    }

    pub fn text(&self, anchor: &TextAnchor) -> Result<&'a str> {
        anchor.select(self.prompt(&anchor.prompt).ok_or(Error::MissingReference)?)
    }

    pub fn project_prompt(
        &self,
        id: &str,
        key: &PromptRef,
        use_id: &str,
        precision: MappingPrecision,
    ) -> Result<Option<(Span, Span)>> {
        let Some(Relation::Semantic(relation)) = self.inner.state.relations.get(id) else {
            return Err(Error::MissingReference);
        };
        let (RelationKind::Mapping(mapping), Endpoint::Object(object)) =
            (&relation.kind, &relation.to)
        else {
            return Err(Error::IncompatibleRange);
        };
        if &mapping.anchor.prompt != key || mapping.precision != precision {
            return Err(Error::IncompatibleRange);
        }
        self.project_span(object, mapping.span, use_id)
    }

    /// Project the proven overlap for either a textual or structured property.
    pub fn overlap(&self, description_id: &str, use_id: &str) -> Result<Option<(Span, Span)>> {
        let description = self
            .description(description_id)
            .ok_or(Error::MissingReference)?;
        self.usage(use_id).ok_or(Error::MissingReference)?;
        let DescriptionScope::Exact(span) = description.scope else {
            return Ok(None);
        };
        self.project_span(&description.object, span, use_id)
    }

    fn project_span(
        &self,
        object: &ObjectRef,
        span: Span,
        use_id: &str,
    ) -> Result<Option<(Span, Span)>> {
        let usage = self.usage(use_id).ok_or(Error::MissingReference)?;
        if object != &usage.object {
            return Ok(None);
        }
        let Some(overlap) = span.intersection(usage.source) else {
            return Ok(None);
        };
        let map = |time: crate::Time| {
            usage
                .target
                .start()
                .checked_add(time.checked_sub(usage.source.start())?)
        };
        Ok(Some((
            overlap,
            Span::new(map(overlap.start())?, map(overlap.end())?)?,
        )))
    }

    pub fn usage(&self, id: &str) -> Option<&'a Use> {
        match self.inner.state.relations.get(id)? {
            Relation::Use(usage) => Some(usage),
            _ => None,
        }
    }

    pub fn description(&self, id: &str) -> Option<&'a Description> {
        match self.inner.state.relations.get(id)? {
            Relation::Description(description) => Some(description),
            _ => None,
        }
    }

    /// Project the supported intersection, preserving the whole original property.
    pub fn project(&self, description_id: &str, use_id: &str) -> Result<Option<Projection<'a>>> {
        let description = self
            .description(description_id)
            .ok_or(Error::MissingReference)?;
        let Some((source_overlap, target_overlap)) = self.overlap(description_id, use_id)? else {
            return Ok(None);
        };
        Ok(Some(Projection {
            revision: self.revision(),
            description,
            property: self
                .property(&description.property)
                .ok_or(Error::MissingReference)?,
            source_overlap,
            target_overlap,
        }))
    }
}
