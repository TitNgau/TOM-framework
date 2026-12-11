use crate::computation::{self, ComputationRecord, ComputationRef, Configuration, Definition};
use crate::{
    AudioVersion, CompositeSpec, Description, DescriptionScope, Domain, Endpoint, Error, Fact,
    IssuerId, ObjectId, ObjectRef, ObjectVersion, OpenProperty, OwnedProperty, Placement,
    PlacementSpec, PropertyRef, PropertyVersion, Query, RelationKind, Result, SemanticRelation,
    TextVersion, Time, Use, VisualVersion,
};
use crate::{
    history::Changes,
    organization::PositionOrder,
    relation::Axis,
    types::{check_id, validate_source},
    versions::Versions,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    str::FromStr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Authority scope, writer session and successful transition number.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Revision {
    scope: u128,
    session: u128,
    sequence: u64,
}

impl Revision {
    pub fn sequence(self) -> u64 {
        self.sequence
    }

    pub(crate) fn next(self) -> Result<Self> {
        Ok(Self {
            sequence: self.sequence.checked_add(1).ok_or(Error::Overflow)?,
            ..self
        })
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:032x}:{:032x}:{}",
            self.scope, self.session, self.sequence
        )
    }
}

impl FromStr for Revision {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        let mut parts = value.split(':');
        let mut identity = || {
            let hex = parts
                .next()
                .filter(|part| part.len() == 32)
                .ok_or(Error::InvalidId)?;
            u128::from_str_radix(hex, 16).map_err(|_| Error::InvalidId)
        };
        let scope = identity()?;
        let session = identity()?;
        let sequence = parts
            .next()
            .and_then(|part| part.parse().ok())
            .ok_or(Error::InvalidId)?;
        if scope == 0 || session == 0 || parts.next().is_some() {
            return Err(Error::InvalidId);
        }
        Ok(Self {
            scope,
            session,
            sequence,
        })
    }
}

impl TryFrom<String> for Revision {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        value.parse()
    }
}

impl From<Revision> for String {
    fn from(revision: Revision) -> Self {
        revision.to_string()
    }
}

pub(crate) fn identity() -> Result<u128> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::IdentityUnavailable)?;
    let value = u128::from_be_bytes(bytes);
    if value == 0 {
        return Err(Error::IdentityUnavailable);
    }
    Ok(value)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Relation {
    Use(Use),
    Description(Description),
    Semantic(SemanticRelation),
    Fact(Arc<Fact>),
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct State {
    pub objects: BTreeSet<ObjectRef>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub computations: BTreeSet<ComputationRef>,
    pub properties: BTreeSet<PropertyRef>,
    pub relations: BTreeMap<String, Relation>,
    pub domains: BTreeMap<String, Domain>,
    pub placements: BTreeMap<String, Placement>,
    #[serde(skip)]
    pub placement_index: BTreeSet<(String, PositionOrder, String)>,
    #[serde(skip)]
    pub mapping_index: BTreeSet<(ObjectRef, Axis, String, bool)>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Catalog {
    pub objects: Versions<ObjectVersion>,
    #[serde(default, skip_serializing_if = "Versions::is_empty")]
    pub computations: Versions<ComputationRecord>,
    pub properties: Versions<PropertyVersion>,
    pub open: Versions<OpenProperty>,
    pub owned: Versions<OwnedProperty>,
}

impl Catalog {
    pub fn audio(&self, key: &ObjectRef) -> Option<&AudioVersion> {
        match self.objects.get(key)? {
            ObjectVersion::Audio(value) => Some(value),
            _ => None,
        }
    }

    pub fn visual(&self, key: &ObjectRef) -> Option<&VisualVersion> {
        match self.objects.get(key)? {
            ObjectVersion::Visual(value) => Some(value),
            _ => None,
        }
    }

    pub fn text(&self, key: &ObjectRef) -> Option<&TextVersion> {
        match self.objects.get(key)? {
            ObjectVersion::Text(value) => Some(value),
            _ => None,
        }
    }

    // The pre-existing finite media rendering port represents stills by one
    // second. The object metadata and organization APIs never use that value.
    pub fn render_duration(&self, key: &ObjectRef) -> Result<Time> {
        match self.objects.get(key).ok_or(Error::MissingReference)? {
            ObjectVersion::Visual(value) if value.boundaries.is_empty() => Time::new(1, 1),
            value => value.duration()?.ok_or(Error::IncompatibleRange),
        }
    }

    pub fn latest(&self, id: ObjectId) -> Option<&ObjectVersion> {
        self.objects
            .last_in(&id.at(1).unwrap(), &id.at(u64::MAX).unwrap())
    }

    pub fn property(&self, key: &PropertyRef) -> Option<&PropertyVersion> {
        self.properties.get(key)
    }

    pub fn open_property(&self, key: &PropertyRef) -> Option<&OpenProperty> {
        self.open.get(key)
    }

    pub fn owned_property(&self, key: &PropertyRef) -> Option<&OwnedProperty> {
        self.owned.get(key)
    }

    pub fn lengths(&self) -> [usize; 5] {
        [
            self.objects.len(),
            self.properties.len(),
            self.open.len(),
            self.owned.len(),
            self.computations.len(),
        ]
    }

    pub fn truncate(&mut self, [objects, properties, open, owned, computations]: [usize; 5]) {
        self.objects.truncate(objects);
        self.properties.truncate(properties);
        self.open.truncate(open);
        self.owned.truncate(owned);
        self.computations.truncate(computations);
    }

    pub fn definition(&self, key: ComputationRef) -> Option<&Definition> {
        match self.computations.get(&key)? {
            ComputationRecord::Definition(definition) => Some(definition),
            _ => None,
        }
    }

    pub fn configuration(&self, key: ComputationRef) -> Option<&Configuration> {
        match self.computations.get(&key)? {
            ComputationRecord::Configuration(configuration) => Some(configuration),
            _ => None,
        }
    }

    pub fn validate_computation(
        &self,
        record: &ComputationRecord,
        state: Option<&State>,
    ) -> Result<()> {
        let active = |key| state.is_none_or(|s| s.computations.contains(&key));
        let definition = |key| active(key).then(|| self.definition(key)).flatten();
        match record {
            ComputationRecord::Definition(def) => {
                let defaults = Configuration {
                    key: def.key,
                    definition: def.key,
                    parameters: Default::default(),
                    resources: vec![],
                };
                computation::compile(def, &defaults, definition, &|| Ok(()))?;
            }
            ComputationRecord::Configuration(config) => {
                computation::compile(
                    definition(config.definition).ok_or(Error::MissingReference)?,
                    config,
                    definition,
                    &|| Ok(()),
                )?;
            }
            ComputationRecord::Streaming(program) => {
                program.validate()?;
                for input in &program.use_inputs {
                    if let Some(state) = state {
                        state.require_object(&input.object)?;
                    }
                    let object = self
                        .objects
                        .get(&input.object)
                        .ok_or(Error::MissingReference)?;
                    if let Some(range) = &input.range {
                        range.validate(object)?;
                    }
                }
            }
            ComputationRecord::Use(spec) => {
                let config = active(spec.configuration)
                    .then(|| self.configuration(spec.configuration))
                    .flatten()
                    .ok_or(Error::MissingReference)?;
                let def = definition(config.definition).ok_or(Error::MissingReference)?;
                spec.validate(def)?;
                for (name, input) in &spec.inputs {
                    if let Some(s) = state {
                        s.require_object(&input.object)?;
                    }
                    let object = self
                        .objects
                        .get(&input.object)
                        .ok_or(Error::MissingReference)?;
                    def.inputs[name].validate_object(object, input.range.as_ref())?;
                }
            }
        }
        Ok(())
    }

    pub fn validate_composite(&self, root: &CompositeSpec) -> Result<()> {
        fn check(
            catalog: &Catalog,
            spec: &CompositeSpec,
            path: &mut BTreeSet<ObjectRef>,
            remaining: &mut usize,
        ) -> Result<()> {
            if path.len() >= 32 || spec.members.len() > 4096 {
                return Err(Error::ResourceLimit);
            }
            if spec.members.is_empty() || !path.insert(spec.key) {
                return Err(Error::IncompatibleRange);
            }
            spec.domain.validate()?;
            let mut slots: BTreeMap<&str, Vec<&crate::Position>> = BTreeMap::new();
            for member in &spec.members {
                *remaining = remaining.checked_sub(1).ok_or(Error::ResourceLimit)?;
                check_id(&member.role)?;
                if member.role.len() > 96
                    || !member.role.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
                    })
                {
                    return Err(Error::InvalidId);
                }
                member.position.validate(&spec.domain)?;
                let role_slots = slots.entry(&member.role).or_default();
                if role_slots
                    .iter()
                    .any(|position| position.conflicts(&member.position))
                {
                    return Err(Error::IncompatibleRange);
                }
                role_slots.push(&member.position);
                let object = catalog
                    .objects
                    .get(&member.object)
                    .ok_or(Error::MissingReference)?;
                match member.role.as_str() {
                    "audio" | "left" | "right"
                        if object.kind() != Some(crate::ObjectKind::Audio) =>
                    {
                        return Err(Error::ObjectKindMismatch);
                    }
                    "picture" if object.kind() != Some(crate::ObjectKind::Visual) => {
                        return Err(Error::ObjectKindMismatch);
                    }
                    "subtitle" if !matches!(object, ObjectVersion::Text(_)) => {
                        return Err(Error::ObjectKindMismatch);
                    }
                    "compound" if !matches!(object, ObjectVersion::Composite(_)) => {
                        return Err(Error::ObjectKindMismatch);
                    }
                    _ => {}
                }
                if let Some(range) = &member.source {
                    range.validate(object)?;
                }
                if let ObjectVersion::Composite(child) = object {
                    check(catalog, child, path, remaining)?;
                }
            }
            path.remove(&spec.key);
            Ok(())
        }
        check(self, root, &mut BTreeSet::new(), &mut 4096)
    }

    fn externalize_texts<E>(
        &mut self,
        mut publish: impl FnMut([u8; 32], &str) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E>
    where
        E: From<Error>,
    {
        let mut published = BTreeSet::new();
        for version in self.objects.iter_mut() {
            if let ObjectVersion::Text(text) = version {
                if published.insert(text.sha256()) {
                    publish(text.sha256(), text.content()?)?;
                }
                text.content = None;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_media_dependencies(
        &self,
        value: &crate::media::MediaObject,
    ) -> Result<()> {
        let crate::media::MediaOrigin::Computed {
            inputs,
            input_ranges,
            usage,
            configuration,
            ..
        } = &value.origin
        else {
            return Ok(());
        };
        for (index, key) in inputs.iter().enumerate() {
            let object = self.objects.get(key).ok_or(Error::MissingReference)?;
            if let Some(Some(range)) = input_ranges.get(index) {
                range.validate(object)?;
            }
        }
        if let Some(usage) = usage {
            let Some(ComputationRecord::Use(spec)) = self.computations.get(usage) else {
                return Err(Error::MissingReference);
            };
            if Some(spec.configuration) != *configuration
                || !spec
                    .inputs
                    .values()
                    .map(|value| value.object)
                    .eq(inputs.iter().copied())
            {
                return Err(Error::IncompatibleRange);
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        let mut objects = BTreeMap::new();
        for version in self.objects.iter() {
            version.validate()?;
            if let ObjectVersion::Composite(spec) = version {
                self.validate_composite(spec)?;
            }
            if let ObjectVersion::Media(value) = version {
                self.validate_media_dependencies(value)?;
            }
            let previous = objects.insert(
                version.key().identity(),
                (version.kind(), version.key().version()),
            );
            if previous.is_some_and(|(kind, _)| kind != version.kind()) {
                return Err(Error::InvalidCheckpoint);
            }
        }
        let mut kinds = BTreeMap::new();
        for record in self.computations.iter() {
            let kind = std::mem::discriminant(record);
            if kinds
                .insert(record.key().0.identity(), kind)
                .is_some_and(|old| old != kind)
            {
                return Err(Error::InvalidCheckpoint);
            }
            self.validate_computation(record, None)?;
        }
        let mut seen_properties = BTreeSet::new();
        for version in self.properties.iter() {
            if !seen_properties.insert(&version.key) {
                return Err(Error::ImmutableVersion);
            }
            check_id(&version.provenance)?;
        }
        for version in self.open.iter() {
            if !seen_properties.insert(&version.key) {
                return Err(Error::ImmutableVersion);
            }
            check_id(&version.representation)?;
            check_id(&version.value)?;
        }
        for version in self.owned.iter() {
            if !seen_properties.insert(&version.property.key) {
                return Err(Error::ImmutableVersion);
            }
            version.validate()?;
        }
        Ok(())
    }
}

impl State {
    pub fn require_object(&self, key: &ObjectRef) -> Result<()> {
        self.objects
            .contains(key)
            .then_some(())
            .ok_or(Error::MissingReference)
    }

    pub fn require_endpoint(&self, endpoint: &Endpoint) -> Result<()> {
        let active = match endpoint {
            Endpoint::Object(key) => self.objects.contains(key),
            Endpoint::Property(key) => self.properties.contains(key),
        };
        active.then_some(()).ok_or(Error::MissingReference)
    }

    pub fn validate_relation(&self, catalog: &Catalog, relation: &Relation) -> Result<()> {
        let object = match relation {
            Relation::Use(usage) => &usage.object,
            Relation::Description(description) => &description.object,
            Relation::Fact(fact) => return self.validate_fact(catalog, fact),
            Relation::Semantic(relation) => {
                self.require_endpoint(&relation.from)?;
                self.require_endpoint(&relation.to)?;
                check_id(&relation.evidence)?;
                if let RelationKind::Mapping(mapping) = &relation.kind {
                    let (Endpoint::Object(text), Endpoint::Object(media)) =
                        (&relation.from, &relation.to)
                    else {
                        return Err(Error::IncompatibleRange);
                    };
                    mapping
                        .anchor
                        .select(catalog.text(text).ok_or(Error::MissingReference)?)?;
                    validate_source(mapping.span, catalog.render_duration(media)?)?;
                }
                return Ok(());
            }
        };
        if !self.objects.contains(object) {
            return Err(Error::MissingReference);
        }
        let duration = catalog.render_duration(object)?;
        match relation {
            Relation::Use(usage) => usage.validate(duration),
            Relation::Description(description) => {
                if !self.properties.contains(&description.property) {
                    return Err(Error::MissingReference);
                }
                if let DescriptionScope::Exact(span) = description.scope {
                    validate_source(span, duration)?;
                }
                Ok(())
            }
            Relation::Semantic(_) | Relation::Fact(_) => unreachable!(),
        }
    }

    pub fn validate_fact(&self, catalog: &Catalog, fact: &Fact) -> Result<()> {
        let roles = |roles: &[crate::Role]| -> Result<()> {
            if roles.is_empty() || roles.len() > 64 {
                return Err(Error::ResourceLimit);
            }
            for role in roles {
                check_id(&role.role)?;
                self.require_object(&role.object)?;
            }
            Ok(())
        };
        match fact {
            Fact::Provenance {
                inputs,
                outputs,
                evidence,
            } => {
                roles(inputs)?;
                roles(outputs)?;
                evidence.validate()
            }
            Fact::Association {
                ends,
                predicate,
                evidence,
            } => {
                roles(ends)?;
                check_id(predicate)?;
                evidence.validate()
            }
            Fact::ContentMap(map) => {
                for region in [&map.source, &map.target] {
                    self.require_object(&region.object)?;
                    region.range.validate(
                        catalog
                            .objects
                            .get(&region.object)
                            .ok_or(Error::MissingReference)?,
                    )?;
                }
                map.validate_structure()
            }
            Fact::Sync {
                left,
                right,
                map,
                evidence,
            } => {
                check_id(&left.id)?;
                check_id(&right.id)?;
                if left.id == right.id || left.generation == 0 || right.generation == 0 {
                    return Err(Error::IncompatibleRange);
                }
                if let Some(id) = map {
                    check_id(id)?;
                }
                // Stale pins are valid historical facts; creation checks live pins.
                evidence.validate()
            }
            Fact::OperationBinding {
                operation,
                sync,
                evidence,
            } => {
                check_id(operation)?;
                check_id(sync)?;
                evidence.validate()
            }
            Fact::Annotation {
                owner,
                schema,
                value,
                evidence,
            } => {
                match owner {
                    crate::AnnotationOwner::Object(key) => self.require_object(key)?,
                    crate::AnnotationOwner::Computation(key)
                        if !self.computations.contains(key) =>
                    {
                        return Err(Error::MissingReference);
                    }
                    crate::AnnotationOwner::Computation(_) => {}
                    crate::AnnotationOwner::Fact(id) => check_id(id)?,
                }
                check_id(schema)?;
                if value.len() > 65536 {
                    return Err(Error::ResourceLimit);
                }
                evidence.validate()
            }
            Fact::ComputationAssociation {
                ends,
                predicate,
                evidence,
            } => {
                computation::identifier(predicate)?;
                if ends.is_empty() || ends.len() > 64 {
                    return Err(Error::ResourceLimit);
                }
                if !ends.iter().all(|key| self.computations.contains(key)) {
                    return Err(Error::MissingReference);
                }
                evidence.validate()
            }
            Fact::ResultOrigin {
                result,
                definition,
                configuration,
                usage,
                output,
                run,
                receipt,
                inputs,
                evidence,
            } => {
                computation::identifier(run)?;
                computation::identifier(output)?;
                computation::digest(receipt)?;
                self.require_object(result)?;
                for input in inputs {
                    self.require_object(input)?;
                }
                if !self.computations.contains(definition)
                    || !self.computations.contains(configuration)
                    || usage.is_some_and(|id| !self.computations.contains(&id))
                {
                    return Err(Error::MissingReference);
                }
                let config = catalog
                    .configuration(*configuration)
                    .ok_or(Error::MissingReference)?;
                let def = catalog
                    .definition(*definition)
                    .ok_or(Error::MissingReference)?;
                let port = def.outputs.get(output).ok_or(Error::MissingReference)?;
                if def.key!=config.definition || usage.is_some_and(|id|!matches!(
                    catalog.computations.get(&id), Some(ComputationRecord::Use(spec)) if spec.configuration==*configuration && spec.outputs.contains(output))) {
                    return Err(Error::InvalidFormat);
                }
                port.validate_object(
                    catalog.objects.get(result).ok_or(Error::MissingReference)?,
                    None,
                )?;
                evidence.validate()
            }
            Fact::Opaque {
                document,
                record,
                evidence,
            } => {
                check_id(document)?;
                check_id(record)?;
                evidence.validate()
            }
        }
    }

    pub fn replace_relation(&mut self, id: &str, relation: Option<Relation>) -> Option<Relation> {
        fn keys(id: &str, relation: &Relation) -> Vec<(ObjectRef, Axis, String, bool)> {
            if let Relation::Fact(fact) = relation
                && let Fact::ContentMap(map) = fact.as_ref()
            {
                return [&map.source, &map.target]
                    .into_iter()
                    .enumerate()
                    .map(|(side, r)| (r.object, r.range.bounds().1, id.to_owned(), side == 1))
                    .collect();
            }
            Vec::new()
        }
        let old = self.relations.remove(id);
        if let Some(value) = &old {
            for key in keys(id, value) {
                self.mapping_index.remove(&key);
            }
        }
        if let Some(value) = relation {
            self.mapping_index.extend(keys(id, &value));
            self.relations.insert(id.to_owned(), value);
        }
        old
    }

    pub fn live_sync(&self, id: &str) -> bool {
        let Some(Relation::Fact(fact)) = self.relations.get(id) else {
            return false;
        };
        let Fact::Sync {
            left, right, map, ..
        } = fact.as_ref()
        else {
            return false;
        };
        let actual = |pin: &crate::PlacementPin| {
            self.placements
                .get(&pin.id)
                .filter(|p| p.generation == pin.generation)
        };
        let (Some(a), Some(b)) = (actual(left), actual(right)) else {
            return false;
        };
        if a.spec.domain != b.spec.domain {
            return false;
        }
        match map {
            None => true,
            Some(id) => {
                let matches_pin = |p: &Placement, r: &crate::Region| {
                    p.spec.object == r.object
                        && p.spec
                            .source
                            .as_ref()
                            .is_none_or(|scope| scope.overlaps(&r.range))
                };
                matches!(self.relations.get(id),Some(Relation::Fact(f)) if matches!(f.as_ref(),Fact::ContentMap(m) if
                (matches_pin(a, &m.source) && matches_pin(b, &m.target)) ||
                (matches_pin(a, &m.target) && matches_pin(b, &m.source))))
            }
        }
    }

    pub fn validate_placement(&self, catalog: &Catalog, spec: &PlacementSpec) -> Result<()> {
        if !self.objects.contains(&spec.object) {
            return Err(Error::MissingReference);
        }
        spec.position.validate(
            self.domains
                .get(&spec.domain)
                .ok_or(Error::MissingReference)?,
        )?;
        if let Some(range) = &spec.source {
            range.validate(
                catalog
                    .objects
                    .get(&spec.object)
                    .ok_or(Error::MissingReference)?,
            )?;
        }
        Ok(())
    }

    pub fn validate_placement_settings(
        &self,
        catalog: &Catalog,
        value: &crate::PlacementSettings,
    ) -> Result<()> {
        use crate::computation::ComputationRecord;
        if value.parameters.len() > 64 {
            return Err(Error::ResourceLimit);
        }
        for id in value.parameters.keys() {
            crate::computation::identifier(id)?;
        }
        if let Some(key) = value.computation {
            if !self.computations.contains(&key) {
                return Err(Error::MissingReference);
            }
            let Some(ComputationRecord::Configuration(config)) = catalog.computations.get(&key)
            else {
                return Err(Error::MissingReference);
            };
            let Some(ComputationRecord::Definition(definition)) =
                catalog.computations.get(&config.definition)
            else {
                return Err(Error::MissingReference);
            };
            definition.resolve(&value.parameters)?;
        }
        Ok(())
    }

    pub fn replace_placement(
        &mut self,
        id: &str,
        placement: Option<Placement>,
    ) -> Option<Placement> {
        let removed = self.placements.remove(id);
        if let Some(old) = &removed {
            self.placement_index.remove(&(
                old.spec.domain.clone(),
                old.spec.position.order(),
                id.to_owned(),
            ));
        }
        if let Some(current) = placement {
            self.placement_index.insert((
                current.spec.domain.clone(),
                current.spec.position.order(),
                id.to_owned(),
            ));
            self.placements.insert(id.to_owned(), current);
        }
        removed
    }

    /// Position generations are allocated monotonically by editing. Restore
    /// verifies uniqueness across the checkpoint before replaying deltas.
    /// Relations remain structurally valid when the placements they pin become stale.
    pub(crate) fn validate_edit(
        &self,
        catalog: &Catalog,
        max_generation: u64,
        delta: &Changes,
    ) -> Result<()> {
        if !delta.objects.is_empty()
            || !delta.properties.is_empty()
            || !delta.computations.is_empty()
            || !delta.domains.is_empty()
        {
            return self.validate(catalog, max_generation);
        }
        for id in delta.placements.keys() {
            if let Some(placement) = self.placements.get(id) {
                check_id(id)?;
                self.validate_placement(catalog, &placement.spec)?;
                self.validate_placement_settings(catalog, &placement.settings)?;
                if placement.generation == 0 || placement.generation > max_generation {
                    return Err(Error::InvalidCheckpoint);
                }
            }
        }
        for id in delta.relations.keys() {
            if let Some(relation) = self.relations.get(id) {
                check_id(id)?;
                self.validate_relation(catalog, relation)?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate(&self, catalog: &Catalog, max_generation: u64) -> Result<()> {
        if self
            .objects
            .iter()
            .any(|key| catalog.objects.get(key).is_none())
            || self.properties.iter().any(|key| {
                catalog.property(key).is_none()
                    && catalog.open_property(key).is_none()
                    && catalog.owned_property(key).is_none()
            })
        {
            return Err(Error::MissingReference);
        }
        for key in &self.objects {
            if let Some(ObjectVersion::Composite(spec)) = catalog.objects.get(key) {
                for member in &spec.members {
                    self.require_object(&member.object)?;
                }
            }
        }
        for key in &self.computations {
            catalog.validate_computation(
                catalog
                    .computations
                    .get(key)
                    .ok_or(Error::MissingReference)?,
                Some(self),
            )?;
        }
        for property in self
            .properties
            .iter()
            .filter_map(|key| catalog.owned_property(key))
        {
            self.require_object(&property.owner)?;
        }
        for (id, relation) in &self.relations {
            check_id(id)?;
            self.validate_relation(catalog, relation)?;
        }
        for (id, domain) in &self.domains {
            check_id(id)?;
            domain.validate()?;
        }
        let mut generations = BTreeSet::new();
        for (id, placement) in &self.placements {
            check_id(id)?;
            self.validate_placement(catalog, &placement.spec)?;
            self.validate_placement_settings(catalog, &placement.settings)?;
            if placement.generation == 0
                || placement.generation > max_generation
                || !generations.insert(placement.generation)
            {
                return Err(Error::InvalidCheckpoint);
            }
        }
        Ok(())
    }
}

/// Opaque, serializable authority checkpoint for a persistence adapter.
/// Restore validates it and starts a fresh writer session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub(crate) revision: Revision,
    pub(crate) state: State,
    pub(crate) catalog: Catalog,
    pub(crate) undo: Vec<Changes>,
    pub(crate) redo: Vec<Changes>,
    pub(crate) max_generation: u64,
}

impl Checkpoint {
    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn knows_object(&self, version: &ObjectRef) -> bool {
        self.catalog.objects.get(version).is_some()
    }

    pub fn media_resource(&self, version: &ObjectRef) -> Option<&str> {
        match self.catalog.objects.get(version)? {
            ObjectVersion::Audio(audio) => Some(&audio.resource),
            ObjectVersion::Visual(visual) => Some(&visual.resource),
            _ => None,
        }
    }

    /// Identifies checkpoints that require readers supporting source-backed media.
    pub fn uses_production_media(&self) -> bool {
        self.catalog
            .objects
            .iter()
            .any(|object| matches!(object, ObjectVersion::Original(_)))
            || self
                .catalog
                .computations
                .iter()
                .any(|record| matches!(record, ComputationRecord::Streaming(_)))
    }

    pub fn original_media(&self, version: &ObjectRef) -> Option<&crate::original::OriginalMedia> {
        match self.catalog.objects.get(version)? {
            ObjectVersion::Original(value) => Some(value),
            _ => None,
        }
    }

    pub fn knows_audio(&self, version: &ObjectRef) -> bool {
        self.catalog.audio(version).is_some()
    }

    /// Publish immutable text resources before saving this detached checkpoint.
    pub fn externalize_texts<E>(
        &mut self,
        publish: impl FnMut([u8; 32], &str) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E>
    where
        E: From<Error>,
    {
        self.catalog.externalize_texts(publish)
    }

    pub fn hydrate_texts<E>(
        &mut self,
        mut load: impl FnMut([u8; 32]) -> std::result::Result<String, E>,
    ) -> std::result::Result<(), E>
    where
        E: From<Error>,
    {
        let mut resources: BTreeMap<[u8; 32], Arc<str>> = BTreeMap::new();
        for version in self.catalog.objects.iter_mut() {
            if let ObjectVersion::Text(text) = version {
                if text.content.is_some() {
                    return Err(Error::InvalidCheckpoint.into());
                }
                let digest = text.sha256();
                text.content = Some(match resources.get(&digest) {
                    Some(content) => Arc::clone(content),
                    None => {
                        let content: Arc<str> = load(digest)?.into();
                        resources.insert(digest, Arc::clone(&content));
                        content
                    }
                });
                text.validate()?;
            }
        }
        Ok(())
    }
}

// File adapters also use an OS writer lock. This lease covers independently
// restored in-memory authorities in the same process.
static WRITERS: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());

struct IssuerLease(u128);

impl IssuerLease {
    fn claim(scope: u128) -> Result<Self> {
        let mut writers = WRITERS.lock().unwrap_or_else(|error| error.into_inner());
        if !writers.insert(scope) {
            return Err(Error::IssuerBusy);
        }
        Ok(Self(scope))
    }
}

impl Drop for IssuerLease {
    fn drop(&mut self) {
        WRITERS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.0);
    }
}

/// In-memory owner of one logical authority. Persistence and file bindings are external.
pub struct Model {
    pub(crate) inner: Checkpoint,
    _issuer_lease: IssuerLease,
}

/// Work performed before a checkpoint can become an authority.
#[derive(Clone, Copy, Debug, Default)]
pub struct RestoreTimings {
    pub current_validation: Duration,
    pub history_validation: Duration,
    pub writer_session: Duration,
}

impl Model {
    pub fn uses_production_media(&self) -> bool {
        self.inner.uses_production_media()
    }

    pub fn new() -> Result<Self> {
        let scope = identity()?;
        Ok(Self {
            _issuer_lease: IssuerLease::claim(scope)?,
            inner: Checkpoint {
                revision: Revision {
                    scope,
                    session: identity()?,
                    sequence: 0,
                },
                state: State::default(),
                catalog: Catalog::default(),
                undo: Vec::new(),
                redo: Vec::new(),
                max_generation: 0,
            },
        })
    }

    pub fn restore(saved: Checkpoint) -> Result<Self> {
        Ok(Self::restore_profiled(saved)?.0)
    }

    pub fn restore_profiled(mut saved: Checkpoint) -> Result<(Self, RestoreTimings)> {
        let current_start = Instant::now();
        let validate_current = || {
            saved.catalog.validate()?;
            saved.state.validate(&saved.catalog, saved.max_generation)?;
            Ok::<_, Error>(())
        };
        let mut issued = BTreeMap::new();
        let historical = saved.undo.iter().chain(&saved.redo).flat_map(|change| {
            change
                .placements
                .iter()
                .filter_map(|(id, value)| value.as_ref().map(|placement| (id, placement)))
        });
        for (id, placement) in saved.state.placements.iter().chain(historical) {
            let generation = placement.generation;
            if generation == 0 || generation > saved.max_generation {
                return Err(Error::InvalidCheckpoint);
            }
            if let Some(previous) = issued.insert(generation, (id, &placement.spec))
                && previous != (id, &placement.spec)
            {
                return Err(Error::InvalidCheckpoint);
            }
        }
        drop(issued);
        validate_current().map_err(|_| Error::InvalidCheckpoint)?;
        let current_validation = current_start.elapsed();
        saved.state.placement_index = saved
            .state
            .placements
            .iter()
            .map(|(id, p)| (p.spec.domain.clone(), p.spec.position.order(), id.clone()))
            .collect();
        for (id, relation) in &saved.state.relations {
            if let Relation::Fact(fact) = relation
                && let Fact::ContentMap(map) = fact.as_ref()
            {
                saved.state.mapping_index.insert((
                    map.source.object,
                    map.source.range.bounds().1,
                    id.clone(),
                    false,
                ));
                saved.state.mapping_index.insert((
                    map.target.object,
                    map.target.range.bounds().1,
                    id.clone(),
                    true,
                ));
            }
        }
        let history_start = Instant::now();
        let mut validate_history = || {
            // Walk the checkpoint's own deltas, then reverse them to restore the
            // original state. A failed walk discards this unopened checkpoint.
            for direction in [&mut saved.undo, &mut saved.redo] {
                for edit in direction.iter() {
                    if let Some(event) = &edit.scope {
                        event.validate(edit)?;
                    }
                }
                if direction.is_empty() {
                    continue;
                }
                let state = &mut saved.state;
                for edit in direction.iter_mut().rev() {
                    let domains_only = edit.objects.is_empty()
                        && edit.properties.is_empty()
                        && edit.computations.is_empty()
                        && edit.placements.is_empty()
                        && edit.relations.is_empty();
                    edit.swap(state);
                    if domains_only {
                        for id in edit.domains.keys() {
                            check_id(id)?;
                            if let Some(domain) = state.domains.get(id) {
                                domain.validate()?;
                            }
                        }
                        for placement in state.placements.values() {
                            if edit.domains.contains_key(&placement.spec.domain) {
                                state.validate_placement(&saved.catalog, &placement.spec)?;
                            }
                        }
                    } else {
                        state.validate_edit(&saved.catalog, saved.max_generation, edit)?;
                    }
                }
                for edit in direction {
                    edit.swap(state);
                }
            }
            Ok::<_, Error>(())
        };
        validate_history().map_err(|_| Error::InvalidCheckpoint)?;
        let history_validation = history_start.elapsed();
        let session_start = Instant::now();
        saved.revision.session = identity()?;
        Ok((
            Self {
                _issuer_lease: IssuerLease::claim(saved.revision.scope)?,
                inner: saved,
            },
            RestoreTimings {
                current_validation,
                history_validation,
                writer_session: session_start.elapsed(),
            },
        ))
    }

    pub fn issuer(&self) -> IssuerId {
        IssuerId::from_value(self.inner.revision.scope).expect("validated authority issuer")
    }

    pub fn new_object_ref(&self) -> Result<ObjectRef> {
        ObjectId::new(self.issuer(), identity()?)?.at(1)
    }

    pub fn next_object_ref(&self, id: ObjectId) -> Result<ObjectRef> {
        if id.issuer() != self.issuer() {
            return Err(Error::ForeignIssuer);
        }
        let last = self
            .inner
            .catalog
            .latest(id)
            .ok_or(Error::MissingReference)?;
        id.at(last.key().version().checked_add(1).ok_or(Error::Overflow)?)
    }

    pub fn fork(&self) -> Result<Self> {
        let mut inner = self.checkpoint();
        inner.revision = Revision {
            scope: identity()?,
            session: identity()?,
            sequence: 0,
        };
        Ok(Self {
            _issuer_lease: IssuerLease::claim(inner.revision.scope)?,
            inner,
        })
    }

    /// Serialize the authority while keeping its large state and history borrowed.
    /// The private catalog copy omits Text bytes after the caller publishes them.
    pub fn checkpoint_for_save<E>(
        &self,
        publish: impl FnMut([u8; 32], &str) -> std::result::Result<(), E>,
    ) -> std::result::Result<impl Serialize + '_, E>
    where
        E: From<Error>,
    {
        #[derive(Serialize)]
        struct SavedCheckpoint<'a> {
            revision: Revision,
            state: &'a State,
            catalog: Catalog,
            undo: &'a [Changes],
            redo: &'a [Changes],
            max_generation: u64,
        }
        let mut catalog = self.inner.catalog.clone();
        catalog.externalize_texts(publish)?;
        Ok(SavedCheckpoint {
            revision: self.inner.revision,
            state: &self.inner.state,
            catalog,
            undo: &self.inner.undo,
            redo: &self.inner.redo,
            max_generation: self.inner.max_generation,
        })
    }

    pub fn checkpoint(&self) -> Checkpoint {
        self.inner.clone()
    }

    pub fn revision(&self) -> Revision {
        self.inner.revision
    }

    pub fn query(&self) -> Query<'_> {
        Query { inner: &self.inner }
    }

    pub fn history_depth(&self) -> (usize, usize) {
        (self.inner.undo.len(), self.inner.redo.len())
    }

    pub(crate) fn require(&self, expected: Revision) -> Result<()> {
        if expected != self.revision() {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edit, Precision, TextAnchor, TextOrigin, TextUnit};

    #[test]
    fn text_in_a_media_free_model_and_immutable_version_after_undo() {
        let mut model = Model::new().unwrap();
        let key = model.new_object_ref().unwrap();
        let author = TextOrigin::Human {
            author: "fixture".into(),
        };
        let version = TextVersion::new(key, "甲é乙", author.clone()).unwrap();
        model
            .commit(
                model.revision(),
                [Edit::RegisterObject(ObjectVersion::Text(version))],
            )
            .unwrap();
        let anchor = TextAnchor {
            text: key,
            unit: TextUnit::Utf8Scalar,
            start: 1,
            end: 2,
        };
        assert_eq!(model.query().text(&anchor).unwrap(), "é");
        model.undo(model.revision()).unwrap();
        let alteration = TextVersion::new(key, "覆盖", author).unwrap();
        assert_eq!(
            model.commit(
                model.revision(),
                [Edit::RegisterObject(ObjectVersion::Text(alteration))]
            ),
            Err(Error::ImmutableVersion)
        );
        model.redo(model.revision()).unwrap();
        assert_eq!(model.query().text(&anchor).unwrap(), "é");
    }

    #[test]
    fn rejects_invalid_history_even_if_current_state_is_valid() {
        let mut model = Model::new().unwrap();
        let key = PropertyRef::new("p", 1).unwrap();
        model
            .commit(
                model.revision(),
                [Edit::RegisterProperty(PropertyVersion {
                    key: key.clone(),
                    text: "test".into(),
                    provenance: "unit test".into(),
                    precision: Precision::Segment,
                })],
            )
            .unwrap();
        let mut checkpoint = model.checkpoint();
        checkpoint.undo[0]
            .properties
            .insert(PropertyRef::new("absent", 1).unwrap(), true);
        assert!(matches!(
            Model::restore(checkpoint),
            Err(Error::InvalidCheckpoint)
        ));
        assert!(model.query().property(&key).is_some());
    }

    #[test]
    fn revision_overflow_does_not_publish_or_push_history() {
        let mut model = Model::new().unwrap();
        model.inner.revision.sequence = u64::MAX;
        let before = model.checkpoint();
        let key = PropertyRef::new("p", 1).unwrap();
        let result = model.commit(
            model.revision(),
            [Edit::RegisterProperty(PropertyVersion {
                key: key.clone(),
                text: "test".into(),
                provenance: "unit test".into(),
                precision: Precision::Segment,
            })],
        );
        assert_eq!(result, Err(Error::Overflow));
        assert!(model.query().property(&key).is_none());
        assert_eq!(before, model.checkpoint());
    }

    #[test]
    fn unwinding_edit_source_rolls_back_reserved_versions() {
        let mut model = Model::new().unwrap();
        let key = PropertyRef::new("abort", 1).unwrap();
        let register = Edit::RegisterProperty(PropertyVersion {
            key: key.clone(),
            text: "before abort".into(),
            provenance: "test".into(),
            precision: Precision::Segment,
        });
        let start = model.revision();
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            model.commit(
                start,
                std::iter::once(register.clone())
                    .chain(std::iter::from_fn(|| panic!("edit producer stopped"))),
            )
        }));
        assert!(unwind.is_err());
        assert_eq!(model.revision(), start);
        assert_eq!(model.history_depth(), (0, 0));
        assert!(model.query().property(&key).is_none());
        let Edit::RegisterProperty(mut replacement) = register else {
            unreachable!()
        };
        replacement.text = "later valid version".into();
        model
            .commit(start, [Edit::RegisterProperty(replacement)])
            .unwrap();
        assert_eq!(
            model.query().property(&key).unwrap().text,
            "later valid version"
        );
    }
}
