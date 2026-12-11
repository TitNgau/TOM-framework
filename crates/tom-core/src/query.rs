use crate::organization::PositionOrder;
use crate::{
    AudioVersion, Checkpoint, Description, DescriptionScope, Domain, Endpoint, Error,
    MappingPrecision, ObjectRef, ObjectVersion, OpenProperty, OwnedProperty, Placement,
    PropertyRef, PropertyVersion, RelationKind, Result, Revision, SemanticRelation, Span,
    TextAnchor, TextVersion, Time, Use, VisualVersion,
};
use crate::{
    ContentRange, Edit, Fact, MappingPage, Position, RelationCursor, model::Relation,
    relation::Axis,
};
use serde::{Deserialize, Serialize};
use std::ops::Bound;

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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementCursor {
    revision: Revision,
    domain: String,
    id: String,
}

#[derive(Debug, Serialize)]
pub struct PlacementPage<'a> {
    pub revision: Revision,
    pub entries: Vec<(&'a str, &'a Placement)>,
    pub next: Option<PlacementCursor>,
}

impl<'a> Query<'a> {
    pub fn revision(&self) -> Revision {
        self.inner.revision
    }

    pub fn computation(
        &self,
        key: crate::computation::ComputationRef,
    ) -> Option<&'a crate::computation::ComputationRecord> {
        self.inner
            .state
            .computations
            .contains(&key)
            .then(|| self.inner.catalog.computations.get(&key))
            .flatten()
    }

    pub fn compile_computation(
        &self,
        config: crate::computation::ComputationRef,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<crate::computation::Compiled> {
        use crate::computation::{self, ComputationRecord};
        let Some(ComputationRecord::Configuration(config)) = self.computation(config) else {
            return Err(Error::MissingReference);
        };
        let resolve = |key| match self.computation(key) {
            Some(ComputationRecord::Definition(def)) => Some(def),
            _ => None,
        };
        computation::compile(
            resolve(config.definition).ok_or(Error::MissingReference)?,
            config,
            resolve,
            check,
        )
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

    pub fn object(&self, key: &ObjectRef) -> Option<&'a ObjectVersion> {
        self.inner
            .state
            .objects
            .contains(key)
            .then(|| self.retained_object(key))
            .flatten()
    }

    pub fn retained_object(&self, key: &ObjectRef) -> Option<&'a ObjectVersion> {
        self.inner.catalog.objects.get(key)
    }

    pub fn text_version(&self, key: &ObjectRef) -> Option<&'a TextVersion> {
        self.inner
            .state
            .objects
            .contains(key)
            .then(|| self.inner.catalog.text(key))
            .flatten()
    }

    pub fn retained_media(&self) -> impl Iterator<Item = &'a crate::media::MediaObject> {
        self.inner
            .catalog
            .objects
            .iter()
            .filter_map(|object| match object {
                ObjectVersion::Media(value) => Some(value.as_ref()),
                _ => None,
            })
    }

    pub fn retained_texts(&self) -> impl Iterator<Item = &'a TextVersion> {
        self.inner
            .catalog
            .objects
            .iter()
            .filter_map(|object| match object {
                ObjectVersion::Text(text) => Some(text),
                _ => None,
            })
    }

    pub fn texts(&self) -> impl Iterator<Item = &'a TextVersion> {
        self.inner.catalog.objects.iter().filter_map(|v| match v {
            ObjectVersion::Text(text) if self.inner.state.objects.contains(&text.key) => Some(text),
            _ => None,
        })
    }

    pub fn owned_property(&self, key: &PropertyRef) -> Option<&'a OwnedProperty> {
        self.inner
            .state
            .properties
            .contains(key)
            .then(|| self.inner.catalog.owned_property(key))
            .flatten()
    }

    pub fn domain(&self, id: &str) -> Option<&'a Domain> {
        self.inner.state.domains.get(id)
    }

    pub fn placement(&self, id: &str) -> Option<&'a Placement> {
        self.inner.state.placements.get(id)
    }

    pub fn placements(
        &self,
        domain: &str,
        limit: usize,
        after: Option<&PlacementCursor>,
    ) -> Result<PlacementPage<'a>> {
        if !(1..=1024).contains(&limit) {
            return Err(Error::ResourceLimit);
        }
        let kind = self.domain(domain).ok_or(Error::MissingReference)?;
        let start = match after {
            Some(cursor) if cursor.revision == self.revision() && cursor.domain == domain => {
                let last = self
                    .placement(&cursor.id)
                    .filter(|p| p.spec.domain == domain)
                    .ok_or(Error::Conflict)?;
                Bound::Excluded((
                    domain.to_owned(),
                    last.spec.position.order(),
                    cursor.id.clone(),
                ))
            }
            Some(_) => return Err(Error::Conflict),
            None => {
                let first = match kind {
                    Domain::Timeline => PositionOrder::Timeline(Time::new(i64::MIN, 1).unwrap()),
                    Domain::Document => PositionOrder::Document(0),
                    Domain::Plane { .. } => PositionOrder::Plane(i64::MIN, i64::MIN),
                };
                Bound::Included((domain.to_owned(), first, String::new()))
            }
        };
        let mut rows = self
            .inner
            .state
            .placement_index
            .range((start, Bound::Unbounded))
            .take_while(|(owner, _, _)| owner == domain);
        let entries: Vec<_> = rows
            .by_ref()
            .take(limit)
            .map(|(_, _, id)| (id.as_str(), &self.inner.state.placements[id]))
            .collect();
        let next = rows
            .next()
            .and_then(|_| entries.last())
            .map(|(id, _)| PlacementCursor {
                revision: self.revision(),
                domain: domain.to_owned(),
                id: (*id).to_owned(),
            });
        Ok(PlacementPage {
            revision: self.revision(),
            entries,
            next,
        })
    }

    pub fn owned_properties(&self) -> impl Iterator<Item = &'a OwnedProperty> {
        self.inner
            .catalog
            .owned
            .iter()
            .filter(|p| self.inner.state.properties.contains(&p.property.key))
    }

    pub fn fact(&self, id: &str) -> Option<&'a Fact> {
        match self.inner.state.relations.get(id)? {
            Relation::Fact(fact) => Some(fact),
            _ => None,
        }
    }

    pub fn facts(&self) -> impl Iterator<Item = (&'a str, &'a Fact)> {
        self.inner
            .state
            .relations
            .iter()
            .filter_map(|(id, row)| match row {
                Relation::Fact(fact) => Some((id.as_str(), fact.as_ref())),
                _ => None,
            })
    }

    pub fn sync_is_live(&self, id: &str) -> bool {
        self.inner.state.live_sync(id)
    }

    pub fn operation_scope(&self, id: &str, operation: &str) -> Option<(ObjectRef, ObjectRef)> {
        let (left, right) = self.operation_placements(id, operation)?;
        Some((left.spec.object, right.spec.object))
    }

    pub fn operation_placements(
        &self,
        id: &str,
        operation: &str,
    ) -> Option<(&'a Placement, &'a Placement)> {
        if !self.operation_is_live(id, operation) {
            return None;
        }
        let Fact::OperationBinding { sync, .. } = self.fact(id)? else {
            return None;
        };
        let Fact::Sync { left, right, .. } = self.fact(sync)? else {
            return None;
        };
        Some((self.placement(&left.id)?, self.placement(&right.id)?))
    }

    pub fn operation_is_live(&self, id: &str, operation: &str) -> bool {
        matches!(self.fact(id),Some(Fact::OperationBinding{operation:declared,sync,..}) if declared==operation && self.sync_is_live(sync))
    }

    pub fn mappings(
        &self,
        object: ObjectRef,
        range: Option<&ContentRange>,
        limit: usize,
        cursor: Option<&RelationCursor>,
    ) -> Result<MappingPage<'a>> {
        if !(1..=1024).contains(&limit) {
            return Err(Error::ResourceLimit);
        }
        let version = self
            .retained_object(&object)
            .ok_or(Error::MissingReference)?;
        if let Some(r) = range {
            r.validate(version)?;
        }
        let start = if let Some(c) = cursor {
            if c.revision != self.revision() || c.object != object || c.range.as_ref() != range {
                return Err(Error::Conflict);
            }
            let Some(Fact::ContentMap(map)) = self.fact(&c.id) else {
                return Err(Error::Conflict);
            };
            let endpoint = if c.reverse { &map.target } else { &map.source };
            if endpoint.object != object {
                return Err(Error::Conflict);
            }
            Bound::Excluded((object, endpoint.range.bounds().1, c.id.clone(), c.reverse))
        } else {
            Bound::Included((
                object,
                range.map(|r| r.bounds().0).unwrap_or(Axis::Samples(0)),
                String::new(),
                false,
            ))
        };
        let mut rows = self
            .inner
            .state
            .mapping_index
            .range((start, Bound::Unbounded))
            .take_while(|(key, _, _, _)| *key == object)
            .filter_map(|(_, _, id, reverse)| {
                let Fact::ContentMap(map) = self.fact(id)? else {
                    return None;
                };
                let endpoint = if *reverse { &map.target } else { &map.source };
                if range.is_some_and(|r| !r.overlaps(&endpoint.range)) {
                    return None;
                }
                Some((id.as_str(), *reverse, map))
            });
        let entries: Vec<_> = rows.by_ref().take(limit).collect();
        let next = rows
            .next()
            .and_then(|_| entries.last())
            .map(|(id, reverse, _)| RelationCursor {
                revision: self.revision(),
                object,
                range: range.cloned(),
                id: (*id).into(),
                reverse: *reverse,
            });
        Ok(MappingPage {
            revision: self.revision(),
            entries,
            next,
        })
    }

    pub fn timeline_at(
        &self,
        domain: &str,
        time: crate::Time,
    ) -> Result<Vec<(&'a str, &'a Placement)>> {
        if self.domain(domain) != Some(&Domain::Timeline) {
            return Err(Error::InvalidFormat);
        }
        Ok(self
            .inner
            .state
            .placements
            .iter()
            .filter_map(|(id, p)| match p.spec.position {
                Position::Time(span)
                    if p.spec.domain == domain && span.start() <= time && time < span.end() =>
                {
                    Some((id.as_str(), p))
                }
                _ => None,
            })
            .collect())
    }

    /// Expand one compound into explicit placements under the caller's transaction.
    /// The compound and its pinned member versions stay in the authority.
    pub fn ungroup(&self, placement: &str, prefix: &str) -> Result<Vec<Edit>> {
        let outer = self.placement(placement).ok_or(Error::MissingReference)?;
        let Some(ObjectVersion::Composite(spec)) = self.object(&outer.spec.object) else {
            return Err(Error::InvalidFormat);
        };
        if outer.spec.source.is_some() || self.domain(&outer.spec.domain) != Some(&spec.domain) {
            return Err(Error::IncompatibleRange);
        }
        let mut edits = vec![Edit::RemovePlacement {
            id: placement.into(),
        }];
        for (i, member) in spec.members.iter().enumerate() {
            self.object(&member.object).ok_or(Error::MissingReference)?;
            let position = match (&outer.spec.position, &member.position) {
                (Position::Time(p), Position::Time(q)) => {
                    let start = p.start().checked_add(q.start())?;
                    let end = p.start().checked_add(q.end())?;
                    if start < p.start() || end > p.end() {
                        return Err(Error::IncompatibleRange);
                    }
                    Position::Time(Span::new(start, end)?)
                }
                (Position::Order(p), Position::Order(q)) => {
                    Position::Order(p.checked_add(*q).ok_or(Error::Overflow)?)
                }
                (
                    Position::Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                    Position::Rect {
                        x: a,
                        y: b,
                        width: w,
                        height: h,
                    },
                ) => {
                    if *a < 0
                        || *b < 0
                        || a.checked_add(i64::from(*w)).ok_or(Error::Overflow)? > i64::from(*width)
                        || b.checked_add(i64::from(*h)).ok_or(Error::Overflow)? > i64::from(*height)
                    {
                        return Err(Error::IncompatibleRange);
                    }
                    Position::Rect {
                        x: x.checked_add(*a).ok_or(Error::Overflow)?,
                        y: y.checked_add(*b).ok_or(Error::Overflow)?,
                        width: *w,
                        height: *h,
                    }
                }
                _ => return Err(Error::IncompatibleRange),
            };
            edits.push(Edit::CreatePlacement {
                id: format!("{prefix}-{i}"),
                spec: crate::PlacementSpec {
                    domain: outer.spec.domain.clone(),
                    object: member.object,
                    source: member.source.clone(),
                    position,
                },
            });
        }
        Ok(edits)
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
        anchor.select(
            self.text_version(&anchor.text)
                .ok_or(Error::MissingReference)?,
        )
    }

    pub fn project_text(
        &self,
        id: &str,
        key: &ObjectRef,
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
        if &mapping.anchor.text != key || mapping.precision != precision {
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
