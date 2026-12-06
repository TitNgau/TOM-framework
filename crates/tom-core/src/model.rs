use crate::{
    AudioVersion, Description, DescriptionScope, Endpoint, Error, ObjectRef, OpenProperty,
    OwnedProperty, PromptRef, PromptVersion, PropertyRef, PropertyVersion, Query, RelationKind,
    Result, SemanticRelation, Time, Use, VisualVersion,
};
use crate::{
    history::Changes,
    types::{check_id, validate_source},
    versions::Versions,
};
use serde::{
    Deserialize, Serialize,
    ser::{SerializeSeq, SerializeStruct},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    str::FromStr,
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
        if parts.next().is_some() {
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

fn identity() -> Result<u128> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::IdentityUnavailable)?;
    Ok(u128::from_be_bytes(bytes))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Relation {
    Use(Use),
    Description(Description),
    Semantic(SemanticRelation),
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct State {
    pub objects: BTreeSet<ObjectRef>,
    pub properties: BTreeSet<PropertyRef>,
    pub relations: BTreeMap<String, Relation>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub prompts: BTreeSet<PromptRef>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Catalog {
    pub audio: Versions<AudioVersion>,
    #[serde(default, skip_serializing_if = "Versions::is_empty")]
    pub visuals: Versions<VisualVersion>,
    pub properties: Versions<PropertyVersion>,
    #[serde(default, skip_serializing_if = "Versions::is_empty")]
    pub open: Versions<OpenProperty>,
    #[serde(default, skip_serializing_if = "Versions::is_empty")]
    pub prompts: Versions<PromptVersion>,
    #[serde(default, skip_serializing_if = "Versions::is_empty")]
    pub owned: Versions<OwnedProperty>,
}

impl Catalog {
    pub fn audio(&self, key: &ObjectRef) -> Option<&AudioVersion> {
        self.audio.get(key)
    }

    pub fn visual(&self, key: &ObjectRef) -> Option<&VisualVersion> {
        self.visuals.get(key)
    }

    pub fn duration(&self, key: &ObjectRef) -> Result<Time> {
        if let Some(audio) = self.audio(key) {
            return audio.pcm.duration();
        }
        self.visual(key)
            .and_then(|visual| visual.boundaries.last().copied())
            .ok_or(Error::MissingReference)
    }

    pub fn property(&self, key: &PropertyRef) -> Option<&PropertyVersion> {
        self.properties.get(key)
    }

    pub fn open_property(&self, key: &PropertyRef) -> Option<&OpenProperty> {
        self.open.get(key)
    }

    pub fn prompt(&self, key: &PromptRef) -> Option<&PromptVersion> {
        self.prompts.get(key)
    }

    pub fn owned_property(&self, key: &PropertyRef) -> Option<&OwnedProperty> {
        self.owned.get(key)
    }

    pub fn lengths(&self) -> [usize; 6] {
        [
            self.audio.len(),
            self.visuals.len(),
            self.properties.len(),
            self.open.len(),
            self.prompts.len(),
            self.owned.len(),
        ]
    }

    pub fn truncate(&mut self, [audio, visuals, properties, open, prompts, owned]: [usize; 6]) {
        self.audio.truncate(audio);
        self.visuals.truncate(visuals);
        self.properties.truncate(properties);
        self.open.truncate(open);
        self.prompts.truncate(prompts);
        self.owned.truncate(owned);
    }

    fn validate(&self) -> Result<()> {
        let mut seen_audio = BTreeSet::new();
        for version in self.audio.iter() {
            if !seen_audio.insert(&version.key) {
                return Err(Error::ImmutableVersion);
            }
            check_id(&version.resource)?;
            version.pcm.byte_len()?;
        }
        for visual in self.visuals.iter() {
            if !seen_audio.insert(&visual.key) {
                return Err(Error::ImmutableVersion);
            }
            visual.validate()?;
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
        let mut seen_prompts = BTreeSet::new();
        for version in self.prompts.iter() {
            if !seen_prompts.insert(&version.key) {
                return Err(Error::ImmutableVersion);
            }
            version.validate()?;
        }
        Ok(())
    }
}

impl State {
    pub fn require_endpoint(&self, endpoint: &Endpoint) -> Result<()> {
        let active = match endpoint {
            Endpoint::Prompt(key) => self.prompts.contains(key),
            Endpoint::Object(key) => self.objects.contains(key),
            Endpoint::Property(key) => self.properties.contains(key),
        };
        active.then_some(()).ok_or(Error::MissingReference)
    }

    pub fn validate_relation(&self, catalog: &Catalog, relation: &Relation) -> Result<()> {
        let object = match relation {
            Relation::Use(usage) => &usage.object,
            Relation::Description(description) => &description.object,
            Relation::Semantic(relation) => {
                self.require_endpoint(&relation.from)?;
                self.require_endpoint(&relation.to)?;
                check_id(&relation.evidence)?;
                if let RelationKind::Mapping(mapping) = &relation.kind {
                    let (Endpoint::Prompt(prompt), Endpoint::Object(media)) =
                        (&relation.from, &relation.to)
                    else {
                        return Err(Error::IncompatibleRange);
                    };
                    mapping
                        .anchor
                        .select(catalog.prompt(prompt).ok_or(Error::MissingReference)?)?;
                    validate_source(mapping.span, catalog.duration(media)?)?;
                }
                return Ok(());
            }
        };
        if !self.objects.contains(object) {
            return Err(Error::MissingReference);
        }
        let duration = catalog.duration(object)?;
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
            Relation::Semantic(_) => unreachable!(),
        }
    }

    fn validate(&self, catalog: &Catalog) -> Result<()> {
        if self
            .objects
            .iter()
            .any(|key| catalog.duration(key).is_err())
            || self.properties.iter().any(|key| {
                catalog.property(key).is_none()
                    && catalog.open_property(key).is_none()
                    && catalog.owned_property(key).is_none()
            })
            || self.prompts.iter().any(|key| catalog.prompt(key).is_none())
        {
            return Err(Error::MissingReference);
        }
        for property in self
            .properties
            .iter()
            .filter_map(|key| catalog.owned_property(key))
        {
            self.require_endpoint(&property.owner)?;
        }
        for (id, relation) in &self.relations {
            check_id(id)?;
            self.validate_relation(catalog, relation)?;
        }
        Ok(())
    }
}

/// Opaque, serializable authority checkpoint for a persistence adapter.
/// Restore validates it and starts a fresh writer session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub(crate) revision: Revision,
    pub(crate) state: State,
    pub(crate) catalog: Catalog,
    pub(crate) undo: Vec<Changes>,
    pub(crate) redo: Vec<Changes>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyCheckpoint {
    revision: Revision,
    state: State,
    catalog: Catalog,
    undo: Vec<State>,
    redo: Vec<State>,
}

impl<'de> Deserialize<'de> for Checkpoint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let saved = LegacyCheckpoint::deserialize(d)?;
        Ok(Self {
            undo: Changes::from_states(&saved.state, &saved.undo),
            redo: Changes::from_states(&saved.state, &saved.redo),
            state: saved.state,
            catalog: saved.catalog,
            revision: saved.revision,
        })
    }
}

struct LegacyStates<'a>(&'a State, &'a [Changes]);

impl Serialize for LegacyStates<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.1.len()))?;
        if !self.1.is_empty() {
            let mut state = self.0.clone();
            let inverse: Vec<_> = self
                .1
                .iter()
                .rev()
                .cloned()
                .map(|mut entry| {
                    entry.swap(&mut state);
                    entry
                })
                .collect();
            for mut entry in inverse.into_iter().rev() {
                seq.serialize_element(&state)?;
                entry.swap(&mut state);
            }
        }
        seq.end()
    }
}

impl Serialize for Checkpoint {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut record = s.serialize_struct("Checkpoint", 5)?;
        record.serialize_field("revision", &self.revision)?;
        record.serialize_field("state", &self.state)?;
        record.serialize_field("catalog", &self.catalog)?;
        record.serialize_field("undo", &LegacyStates(&self.state, &self.undo))?;
        record.serialize_field("redo", &LegacyStates(&self.state, &self.redo))?;
        record.end()
    }
}

/// Compact checkpoint serialization for a persistence adapter that explicitly supports it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactCheckpoint {
    revision: Revision,
    state: State,
    catalog: Catalog,
    undo: Vec<Changes>,
    redo: Vec<Changes>,
}

impl From<Checkpoint> for CompactCheckpoint {
    fn from(value: Checkpoint) -> Self {
        let Checkpoint {
            revision,
            state,
            catalog,
            undo,
            redo,
        } = value;
        Self {
            revision,
            state,
            catalog,
            undo,
            redo,
        }
    }
}

impl From<CompactCheckpoint> for Checkpoint {
    fn from(value: CompactCheckpoint) -> Self {
        let CompactCheckpoint {
            revision,
            state,
            catalog,
            undo,
            redo,
        } = value;
        Self {
            revision,
            state,
            catalog,
            undo,
            redo,
        }
    }
}

impl Checkpoint {
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Includes versions that are currently reachable only from history.
    pub fn requires_extended_schema(&self) -> bool {
        !self.catalog.visuals.is_empty() || !self.catalog.open.is_empty()
    }

    pub fn requires_expression_schema(&self) -> bool {
        !self.catalog.prompts.is_empty()
            || !self.catalog.owned.is_empty()
            || !self.state.prompts.is_empty()
            || self
                .state
                .relations
                .values()
                .any(|r| matches!(r, Relation::Semantic(_)))
            || self.undo.iter().chain(&self.redo).any(|changes| {
                changes.prompts.values().any(|present| *present)
                    || changes
                        .relations
                        .values()
                        .any(|r| matches!(r, Some(Relation::Semantic(_))))
            })
    }

    pub fn knows_object(&self, version: &ObjectRef) -> bool {
        self.catalog.duration(version).is_ok()
    }

    pub fn knows_audio(&self, version: &ObjectRef) -> bool {
        self.catalog.audio(version).is_some()
    }
}

/// In-memory owner of one logical authority. Persistence and file bindings are external.
pub struct Model {
    pub(crate) inner: Checkpoint,
}

/// Work performed before a checkpoint can become an authority.
#[derive(Clone, Copy, Debug, Default)]
pub struct RestoreTimings {
    pub current_validation: Duration,
    pub history_validation: Duration,
    pub writer_session: Duration,
}

impl Model {
    pub fn new() -> Result<Self> {
        Ok(Self {
            inner: Checkpoint {
                revision: Revision {
                    scope: identity()?,
                    session: identity()?,
                    sequence: 0,
                },
                state: State::default(),
                catalog: Catalog::default(),
                undo: Vec::new(),
                redo: Vec::new(),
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
            saved.state.validate(&saved.catalog)?;
            Ok::<_, Error>(())
        };
        validate_current().map_err(|_| Error::InvalidCheckpoint)?;
        let current_validation = current_start.elapsed();
        let history_start = Instant::now();
        let validate_history = || {
            for direction in [&saved.undo, &saved.redo] {
                if direction.is_empty() {
                    continue;
                }
                let mut state = saved.state.clone();
                for mut edit in direction.iter().rev().cloned() {
                    edit.swap(&mut state);
                    state.validate(&saved.catalog)?;
                }
            }
            Ok::<_, Error>(())
        };
        validate_history().map_err(|_| Error::InvalidCheckpoint)?;
        let history_validation = history_start.elapsed();
        let session_start = Instant::now();
        saved.revision.session = identity()?;
        Ok((
            Self { inner: saved },
            RestoreTimings {
                current_validation,
                history_validation,
                writer_session: session_start.elapsed(),
            },
        ))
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
    use crate::{Edit, Precision, PromptOrigin, TextAnchor, TextUnit};

    #[test]
    fn prompt_in_a_media_free_model_and_immutable_version_after_undo() {
        let mut model = Model::new().unwrap();
        let key = PromptRef::new("fixture/standalone", 1).unwrap();
        let mut version = PromptVersion {
            key: key.clone(),
            text: "甲é乙".into(),
            origin: PromptOrigin::Human {
                author: "fixture".into(),
            },
        };
        model
            .commit(model.revision(), [Edit::RegisterPrompt(version.clone())])
            .unwrap();
        assert!(model.inner.state.objects.is_empty());
        let anchor = TextAnchor {
            prompt: key,
            unit: TextUnit::Utf8Scalar,
            start: 1,
            end: 2,
        };
        assert_eq!(model.query().text(&anchor).unwrap(), "é");
        model.undo(model.revision()).unwrap();
        version.text = "覆盖".into();
        assert_eq!(
            model.commit(model.revision(), [Edit::RegisterPrompt(version)]),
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
