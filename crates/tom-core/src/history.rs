//! Reversible changes to the authority. Keys are captured once per transaction.
use crate::{
    Edit, ObjectRef, PromptRef, PropertyRef,
    model::{Relation, State},
};
use serde::{Deserialize, Serialize, de::Deserializer, ser::Serializer};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Changes {
    #[serde(with = "pairs", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub objects: BTreeMap<ObjectRef, bool>,
    #[serde(with = "pairs", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<PropertyRef, bool>,
    #[serde(with = "pairs", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prompts: BTreeMap<PromptRef, bool>,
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
            Edit::RegisterAudio(v) => mark(&mut self.objects, &state.objects, &v.key),
            Edit::RegisterVisual(v) => mark(&mut self.objects, &state.objects, &v.key),
            Edit::RegisterProperty(v) => mark(&mut self.properties, &state.properties, &v.key),
            Edit::RegisterOpenProperty(v) => mark(&mut self.properties, &state.properties, &v.key),
            Edit::RegisterOwnedProperty(v) => {
                mark(&mut self.properties, &state.properties, &v.property.key)
            }
            Edit::RegisterPrompt(v) => mark(&mut self.prompts, &state.prompts, &v.key),
            Edit::AddUse { id, .. }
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
        self.objects.retain(|k, v| *v != state.objects.contains(k));
        self.properties
            .retain(|k, v| *v != state.properties.contains(k));
        self.prompts.retain(|k, v| *v != state.prompts.contains(k));
        self.relations
            .retain(|k, v| v.as_ref() != state.relations.get(k));
        !(self.objects.is_empty()
            && self.properties.is_empty()
            && self.prompts.is_empty()
            && self.relations.is_empty())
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
        swap_set(&mut self.properties, &mut state.properties);
        swap_set(&mut self.prompts, &mut state.prompts);
        for (id, relation) in &mut self.relations {
            *relation = match relation.take() {
                Some(value) => state.relations.insert(id.clone(), value),
                None => state.relations.remove(id),
            };
        }
    }

    pub fn between(from: &State, to: &State) -> Self {
        fn membership<K: Clone + Ord>(from: &BTreeSet<K>, to: &BTreeSet<K>) -> BTreeMap<K, bool> {
            from.difference(to)
                .map(|k| (k.clone(), false))
                .chain(to.difference(from).map(|k| (k.clone(), true)))
                .collect()
        }
        let mut relations = BTreeMap::new();
        for (id, old) in &from.relations {
            if to.relations.get(id) != Some(old) {
                relations.insert(id.clone(), to.relations.get(id).cloned());
            }
        }
        for (id, new) in &to.relations {
            if !from.relations.contains_key(id) {
                relations.insert(id.clone(), Some(new.clone()));
            }
        }
        Self {
            objects: membership(&from.objects, &to.objects),
            properties: membership(&from.properties, &to.properties),
            prompts: membership(&from.prompts, &to.prompts),
            relations,
        }
    }

    pub fn from_states(current: &State, states: &[State]) -> Vec<Self> {
        let mut changes = Vec::with_capacity(states.len());
        let mut previous = current;
        for next in states.iter().rev() {
            changes.push(Self::between(previous, next));
            previous = next;
        }
        changes.reverse();
        changes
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
