//! Reversible changes to the authority. Keys are captured once per transaction.
use crate::{
    Domain, Edit, ObjectRef, Placement, PropertyRef,
    model::{Relation, State},
};
use serde::{Deserialize, Serialize, de::Deserializer, ser::Serializer};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Changes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<crate::scoped::Event>,
    #[serde(with = "pairs", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub objects: BTreeMap<ObjectRef, bool>,
    #[serde(with = "pairs", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub computations: BTreeMap<crate::computation::ComputationRef, bool>,
    #[serde(with = "pairs", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<PropertyRef, bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub domains: BTreeMap<String, Option<Domain>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub placements: BTreeMap<String, Option<Placement>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub relations: BTreeMap<String, Option<Relation>>,
}

impl Changes {
    pub fn record(&mut self, state: &State, edit: &Edit) {
        fn mark<K: Clone + Ord>(field: &mut BTreeMap<K, bool>, set: &BTreeSet<K>, key: &K) {
            if !field.contains_key(key) {
                field.insert(key.clone(), set.contains(key));
            }
        }
        match edit {
            Edit::RegisterObject(v) | Edit::AdmitObject(v) => {
                mark(&mut self.objects, &state.objects, v.key())
            }
            Edit::RegisterComputation(v) | Edit::AdmitComputation(v) => {
                mark(&mut self.computations, &state.computations, v.key());
            }
            Edit::ReactivateObject(key) => mark(&mut self.objects, &state.objects, key),
            Edit::CreateDomain { id, .. } => {
                self.domains
                    .entry(id.clone())
                    .or_insert_with(|| state.domains.get(id).cloned());
            }
            Edit::CreatePlacement { id, .. }
            | Edit::ChangePlacement { id, .. }
            | Edit::SetPlacementSettings { id, .. }
            | Edit::RemovePlacement { id } => {
                self.placements
                    .entry(id.clone())
                    .or_insert_with(|| state.placements.get(id).cloned());
            }
            Edit::RegisterProperty(v) => mark(&mut self.properties, &state.properties, &v.key),
            Edit::RegisterOpenProperty(v) => mark(&mut self.properties, &state.properties, &v.key),
            Edit::RegisterOwnedProperty(v) => {
                mark(&mut self.properties, &state.properties, &v.property.key)
            }
            Edit::PutFact { id, .. }
            | Edit::AddUse { id, .. }
            | Edit::TrimUse { id, .. }
            | Edit::MoveUse { id, .. }
            | Edit::AddDescription { id, .. }
            | Edit::AddRelation { id, .. }
            | Edit::RemoveRelation { id } => {
                if !self.relations.contains_key(id) {
                    self.relations
                        .insert(id.clone(), state.relations.get(id).cloned());
                }
            }
        }
    }

    pub fn retain_changed(&mut self, state: &State) -> bool {
        self.computations
            .retain(|k, v| *v != state.computations.contains(k));
        self.objects.retain(|k, v| *v != state.objects.contains(k));
        self.properties
            .retain(|k, v| *v != state.properties.contains(k));
        self.domains
            .retain(|k, v| v.as_ref() != state.domains.get(k));
        self.placements
            .retain(|k, v| v.as_ref() != state.placements.get(k));
        self.relations
            .retain(|k, v| v.as_ref() != state.relations.get(k));
        !(self.objects.is_empty()
            && self.computations.is_empty()
            && self.properties.is_empty()
            && self.domains.is_empty()
            && self.placements.is_empty()
            && self.relations.is_empty())
    }

    pub fn capture(&self, state: &State) -> Self {
        Self {
            scope: None,
            objects: self
                .objects
                .keys()
                .map(|key| (*key, state.objects.contains(key)))
                .collect(),
            computations: self
                .computations
                .keys()
                .map(|key| (*key, state.computations.contains(key)))
                .collect(),
            properties: self
                .properties
                .keys()
                .map(|key| (key.clone(), state.properties.contains(key)))
                .collect(),
            domains: self
                .domains
                .keys()
                .map(|key| (key.clone(), state.domains.get(key).cloned()))
                .collect(),
            placements: self
                .placements
                .keys()
                .map(|key| (key.clone(), state.placements.get(key).cloned()))
                .collect(),
            relations: self
                .relations
                .keys()
                .map(|key| (key.clone(), state.relations.get(key).cloned()))
                .collect(),
        }
    }

    pub fn same_values(&self, other: &Self) -> bool {
        self.objects == other.objects
            && self.computations == other.computations
            && self.properties == other.properties
            && self.domains == other.domains
            && self.placements == other.placements
            && self.relations == other.relations
    }

    pub fn has_same_keys(&self, other: &Self) -> bool {
        self.objects.keys().eq(other.objects.keys())
            && self.computations.keys().eq(other.computations.keys())
            && self.properties.keys().eq(other.properties.keys())
            && self.domains.keys().eq(other.domains.keys())
            && self.placements.keys().eq(other.placements.keys())
            && self.relations.keys().eq(other.relations.keys())
    }

    /// Apply these values and turn this entry into its inverse.
    pub fn swap(&mut self, state: &mut State) {
        fn swap_set<K: Clone + Ord>(values: &mut BTreeMap<K, bool>, state: &mut BTreeSet<K>) {
            for (key, present) in values {
                *present = if *present {
                    !state.insert(key.clone())
                } else {
                    state.remove(key)
                };
            }
        }
        swap_set(&mut self.objects, &mut state.objects);
        swap_set(&mut self.computations, &mut state.computations);
        swap_set(&mut self.properties, &mut state.properties);
        for (id, domain) in &mut self.domains {
            *domain = match domain.take() {
                Some(value) => state.domains.insert(id.clone(), value),
                None => state.domains.remove(id),
            };
        }
        for (id, placement) in &mut self.placements {
            *placement = state.replace_placement(id, placement.take());
        }
        for (id, relation) in &mut self.relations {
            *relation = state.replace_relation(id, relation.take());
        }
    }
}

mod pairs {
    use super::*;

    pub fn serialize<K: Serialize, S: Serializer>(
        map: &BTreeMap<K, bool>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(map.iter())
    }

    pub fn deserialize<'de, K: Ord + Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<K, bool>, D::Error> {
        let mut map = BTreeMap::new();
        for (key, value) in Vec::<(K, bool)>::deserialize(deserializer)? {
            if map.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("duplicate history membership"));
            }
        }
        Ok(map)
    }
}
