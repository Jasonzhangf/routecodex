use crate::diagnostics::ProtocolIrError;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use std::fmt;

fn raw_insert(
    entries: &mut Vec<(String, Box<RawValue>)>,
    key: impl Into<String>,
    value: Box<RawValue>,
) {
    let key = key.into();
    if let Some((_, existing)) = entries.iter_mut().find(|(entry_key, _)| *entry_key == key) {
        *existing = value;
    } else {
        entries.push((key, value));
    }
}

fn collect_raw_entries<'de, A: MapAccess<'de>>(
    map: &mut A,
) -> Result<Vec<(String, Box<RawValue>)>, A::Error> {
    let mut entries = Vec::new();
    while let Some(key) = map.next_key::<String>()? {
        let value = map.next_value::<Box<RawValue>>()?;
        entries.push((key, value));
    }
    Ok(entries)
}

/// Unknown/opaque protocol fields preserved as raw JSON values.
#[derive(Debug, Clone, Default)]
pub struct Extensions {
    entries: Vec<(String, Box<RawValue>)>,
}

impl Extensions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: Vec<(String, Box<RawValue>)>) -> Self {
        Self { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, key: &str) -> Option<&RawValue> {
        self.entries
            .iter()
            .find(|(entry_key, _)| entry_key == key)
            .map(|(_, value)| value.as_ref())
    }

    pub fn take(&mut self, key: &str) -> Option<Box<RawValue>> {
        let index = self
            .entries
            .iter()
            .position(|(entry_key, _)| entry_key == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn insert_raw(&mut self, key: impl Into<String>, value: Box<RawValue>) {
        raw_insert(&mut self.entries, key, value);
    }

    pub fn insert_value<T: Serialize>(
        &mut self,
        key: impl Into<String>,
        value: &T,
    ) -> Result<(), ProtocolIrError> {
        let raw = serde_json::value::to_raw_value(value)?;
        self.insert_raw(key, raw);
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &RawValue)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_ref()))
    }

    pub fn into_entries(self) -> Vec<(String, Box<RawValue>)> {
        self.entries
    }
}

impl PartialEq for Extensions {
    fn eq(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len()
            && self.entries.iter().zip(other.entries.iter()).all(
                |((left_key, left), (right_key, right))| {
                    left_key == right_key && left.get() == right.get()
                },
            )
    }
}

impl Eq for Extensions {}

impl Serialize for Extensions {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for (key, value) in &self.entries {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

struct ExtensionsVisitor;

impl<'de> Visitor<'de> for ExtensionsVisitor {
    type Value = Extensions;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object preserving unknown raw fields")
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        Ok(Extensions {
            entries: collect_raw_entries(&mut map)?,
        })
    }
}

impl<'de> Deserialize<'de> for Extensions {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(ExtensionsVisitor)
    }
}

/// JSON object represented as ordered raw fields.
///
/// The engine parses wire input directly into this representation; it does not
/// construct a `serde_json::Value` tree, so untouched fields move as raw JSON
/// values into typed nodes or `Extensions` without intermediate re-serialization.
#[derive(Debug, Clone, Default)]
pub struct WireObject {
    entries: Vec<(String, Box<RawValue>)>,
}

impl WireObject {
    pub fn parse(bytes: &[u8]) -> Result<Self, ProtocolIrError> {
        Ok(serde_json::from_slice(bytes)?)
    }

    pub fn from_entries(entries: Vec<(String, Box<RawValue>)>) -> Self {
        Self { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(entry_key, _)| entry_key == key)
    }

    pub fn get(&self, key: &str) -> Option<&RawValue> {
        self.entries
            .iter()
            .find(|(entry_key, _)| entry_key == key)
            .map(|(_, value)| value.as_ref())
    }

    pub fn take(&mut self, key: &str) -> Option<Box<RawValue>> {
        let index = self
            .entries
            .iter()
            .position(|(entry_key, _)| entry_key == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn insert_raw(&mut self, key: impl Into<String>, value: Box<RawValue>) {
        raw_insert(&mut self.entries, key, value);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &RawValue)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_ref()))
    }

    pub fn into_extensions(self) -> Extensions {
        Extensions {
            entries: self.entries,
        }
    }

    pub fn into_entries(self) -> Vec<(String, Box<RawValue>)> {
        self.entries
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, ProtocolIrError> {
        Ok(serde_json::to_vec(self)?)
    }
}

impl Serialize for WireObject {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for (key, value) in &self.entries {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

struct WireObjectVisitor;

impl<'de> Visitor<'de> for WireObjectVisitor {
    type Value = WireObject;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        Ok(WireObject {
            entries: collect_raw_entries(&mut map)?,
        })
    }
}

impl<'de> Deserialize<'de> for WireObject {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(WireObjectVisitor)
    }
}
