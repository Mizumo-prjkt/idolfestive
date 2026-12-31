use indexmap::IndexMap;
use serde::de::{DeserializeOwned, SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::hash::Hash;
use std::marker::PhantomData;

/// KLab SIFAS `Dictionary_2_<K>_<V>` wire format:
/// serializes as a flat JSON array `[k1, v1, k2, v2, ...]` with insertion order preserved,
/// and `[]` when empty. Values may be `null`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KlabDict<K: Eq + Hash, V> {
    pub map: IndexMap<K, Option<V>>,
}

impl<K: Eq + Hash, V> Default for KlabDict<K, V> {
    fn default() -> Self {
        Self {
            map: IndexMap::new(),
        }
    }
}

impl<K: Eq + Hash, V> KlabDict<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn insert(&mut self, key: K, value: V) {
        self.map.insert(key, Some(value));
    }

    pub fn insert_null(&mut self, key: K) {
        self.map.insert(key, None);
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key).and_then(|v| v.as_ref())
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.map.get_mut(key).and_then(|v| v.as_mut())
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, Option<&V>)> {
        self.map.iter().map(|(k, v)| (k, v.as_ref()))
    }
}

impl<K, V> Serialize for KlabDict<K, V>
where
    K: Eq + Hash + Serialize,
    V: Serialize,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.map.len() * 2))?;
        for (k, v) in &self.map {
            seq.serialize_element(k)?;
            seq.serialize_element(v)?;
        }
        seq.end()
    }
}

impl<'de, K, V> Deserialize<'de> for KlabDict<K, V>
where
    K: Eq + Hash + DeserializeOwned,
    V: DeserializeOwned,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DictVisitor<K, V>(PhantomData<(K, V)>);

        impl<'de, K, V> Visitor<'de> for DictVisitor<K, V>
        where
            K: Eq + Hash + DeserializeOwned,
            V: DeserializeOwned,
        {
            type Value = KlabDict<K, V>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a flat alternating [key, value, ...] JSON array or null")
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(KlabDict::new())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut map = IndexMap::new();
                while let Some(k) = seq.next_element::<K>()? {
                    let v: Option<V> = seq
                        .next_element()?
                        .ok_or_else(|| serde::de::Error::custom("odd number of elements in KlabDict"))?;
                    map.insert(k, v);
                }
                Ok(KlabDict { map })
            }
        }

        deserializer.deserialize_any(DictVisitor(PhantomData))
    }
}

/// KLab SIFAS `List_1_<T>` / `<T>__Array`: deserializes `null` as empty `Vec` and always serializes as `[...]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KlabList<T>(pub Vec<T>);

pub type KlabArray<T> = KlabList<T>;

impl<T> Default for KlabList<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> KlabList<T> {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn push(&mut self, item: T) {
        self.0.push(item);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_slice(&self) -> &[T] {
        &self.0
    }
}

impl<T> From<Vec<T>> for KlabList<T> {
    fn from(v: Vec<T>) -> Self {
        Self(v)
    }
}

impl<T: Serialize> Serialize for KlabList<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for KlabList<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let opt = Option::<Vec<T>>::deserialize(deserializer)?;
        Ok(Self(opt.unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn klab_dict_flat_array_roundtrip() {
        let mut d = KlabDict::<i32, String>::new();
        d.insert(10, "honoka".into());
        d.insert_null(20);
        d.insert(30, "eli".into());

        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(json, r#"[10,"honoka",20,null,30,"eli"]"#);

        let parsed: KlabDict<i32, String> = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, d);

        let empty_json = serde_json::to_string(&KlabDict::<i32, i32>::new()).unwrap();
        assert_eq!(empty_json, "[]");
    }

    #[test]
    fn klab_list_handles_null() {
        let parsed: KlabList<i32> = serde_json::from_str("null").unwrap();
        assert!(parsed.is_empty());
        assert_eq!(serde_json::to_string(&parsed).unwrap(), "[]");
    }
}
