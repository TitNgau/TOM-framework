//! Version registration order is preserved on the wire and in public iteration.
use crate::{
    AudioVersion, ObjectRef, OpenProperty, OwnedProperty, PromptRef, PromptVersion, PropertyRef,
    PropertyVersion, VisualVersion,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt::Debug};

pub(crate) trait Version {
    type Key: Clone + Debug + Ord;
    fn key(&self) -> &Self::Key;
}

macro_rules! version {
    ($record:ty, $key:ty, $($field:ident).+) => {
        impl Version for $record {
            type Key = $key;
            fn key(&self) -> &Self::Key {
                &self.$($field).+
            }
        }
    };
}
version!(AudioVersion, ObjectRef, key);
version!(VisualVersion, ObjectRef, key);
version!(PropertyVersion, PropertyRef, key);
version!(OpenProperty, PropertyRef, key);
version!(OwnedProperty, PropertyRef, property.key);
version!(PromptVersion, PromptRef, key);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Versions<T: Version> {
    ordered: Vec<T>,
    indices: BTreeMap<T::Key, usize>,
}

impl<T: Version> Default for Versions<T> {
    fn default() -> Self {
        Self {
            ordered: Vec::new(),
            indices: BTreeMap::new(),
        }
    }
}

impl<T: Version> Versions<T> {
    pub fn get(&self, key: &T::Key) -> Option<&T> {
        self.indices.get(key).map(|&i| &self.ordered[i])
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.ordered.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.ordered.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ordered.len()
    }

    pub fn push(&mut self, value: T) {
        self.indices.insert(value.key().clone(), self.ordered.len());
        self.ordered.push(value);
    }

    pub fn truncate(&mut self, len: usize) {
        while self.ordered.len() > len {
            let value = self.ordered.pop().unwrap();
            self.indices.remove(value.key());
        }
    }
}

impl<T: Version + Serialize> Serialize for Versions<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.ordered.serialize(s)
    }
}

impl<'de, T: Version + Deserialize<'de>> Deserialize<'de> for Versions<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let ordered = Vec::<T>::deserialize(d)?;
        let mut indices = BTreeMap::new();
        for (i, version) in ordered.iter().enumerate() {
            if indices.insert(version.key().clone(), i).is_some() {
                return Err(serde::de::Error::custom("duplicate immutable version"));
            }
        }
        Ok(Self { ordered, indices })
    }
}
