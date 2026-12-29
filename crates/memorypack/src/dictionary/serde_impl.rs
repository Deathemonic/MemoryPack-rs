use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::marker::PhantomData;

use super::map::Dictionary;

impl<K, V, S> serde::Serialize for Dictionary<K, V, S>
where
    K: serde::Serialize,
    V: serde::Serialize
{
    fn serialize<Ser>(&self, serializer: Ser) -> Result<Ser::Ok, Ser::Error>
    where
        Ser: serde::Serializer
    {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(self.len()))?;

        for (key, value) in self {
            map.serialize_entry(key, value)?;
        }

        map.end()
    }
}

impl<'de, K, V, S> serde::Deserialize<'de> for Dictionary<K, V, S>
where
    K: serde::Deserialize<'de> + Eq + Hash,
    V: serde::Deserialize<'de>,
    S: BuildHasher + Default
{
    fn deserialize<De>(deserializer: De) -> Result<Self, De::Error>
    where
        De: serde::Deserializer<'de>
    {
        use serde::de::{MapAccess, Visitor};

        struct DictVisitor<K, V, S>(PhantomData<(K, V, S)>);

        impl<'de, K, V, S> Visitor<'de> for DictVisitor<K, V, S>
        where
            K: serde::Deserialize<'de> + Eq + Hash,
            V: serde::Deserialize<'de>,
            S: BuildHasher + Default
        {
            type Value = Dictionary<K, V, S>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map")
            }

            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>
            {
                let mut dict = Dictionary::with_capacity_and_hasher(
                    access.size_hint().unwrap_or(0),
                    S::default()
                );

                while let Some((key, value)) = access.next_entry()? {
                    dict.insert(key, value);
                }

                Ok(dict)
            }
        }

        deserializer.deserialize_map(DictVisitor(PhantomData))
    }
}
