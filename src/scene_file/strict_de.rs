//! WP-I3: fixed-size arrays read exactly their size.
//!
//! serde reads a Rust array `[T; N]` (and a tuple) through
//! `Deserializer::deserialize_tuple(N, ..)`, whose visitor takes the
//! first `N` elements of the sequence and returns. toml 0.8 (toml_edit
//! 0.22 `de/array.rs`, `ArraySeqAccess`) never checks that the sequence
//! is then exhausted, so `position = [1, 2, 3, 4]` was read as
//! `[1, 2, 3]` and the 4 was dropped without a word.
//!
//! [`Strict`] wraps a deserializer and passes every value through
//! itself (maps, sequences, options, newtypes, enums, seeds), and turns
//! each `deserialize_tuple(N, ..)` into: read the `N` elements, then
//! fail with "invalid length M, expected N values" if the sequence holds
//! more. One wrapper at the parse entry points ([`from_str`]) covers
//! every fixed-size array of every scene table, present and future;
//! too few values were already an error (serde's own `invalid_length`).
//! The error is raised while the array is being read, so toml attaches
//! the array's line and column to it.

use serde::de::{self, DeserializeSeed, Deserializer, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor};
use std::fmt;

/// `toml::from_str` with exact fixed-size arrays.
pub(crate) fn from_str<T: de::DeserializeOwned>(text: &str) -> Result<T, toml::de::Error> {
    T::deserialize(Strict(toml::Deserializer::new(text)))
}

/// A deserializer whose fixed-size reads are exact (see the module doc).
pub(crate) struct Strict<D>(pub D);

/// A visitor whose nested deserializers are [`Strict`] too.
struct V<X>(X);

/// The visitor of a `deserialize_tuple(len, ..)`: also checks the
/// sequence is exhausted after `len` elements.
struct TupleV<X> {
    inner: X,
    len: usize,
}

struct Seq<A>(A);
struct Map<A>(A);
struct Enum<A>(A);
struct Variant<A>(A);
struct Seed<S>(S);

macro_rules! forward {
    ($($method:ident),*) => {
        $(
            fn $method<Vis: Visitor<'de>>(self, visitor: Vis) -> Result<Vis::Value, Self::Error> {
                self.0.$method(V(visitor))
            }
        )*
    };
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Strict<D> {
    type Error = D::Error;

    forward!(
        deserialize_any, deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32,
        deserialize_i64, deserialize_i128, deserialize_u8, deserialize_u16, deserialize_u32,
        deserialize_u64, deserialize_u128, deserialize_f32, deserialize_f64, deserialize_char,
        deserialize_str, deserialize_string, deserialize_bytes, deserialize_byte_buf,
        deserialize_option, deserialize_unit, deserialize_seq, deserialize_map,
        deserialize_identifier, deserialize_ignored_any
    );

    fn deserialize_unit_struct<Vis: Visitor<'de>>(self, name: &'static str, visitor: Vis) -> Result<Vis::Value, Self::Error> {
        self.0.deserialize_unit_struct(name, V(visitor))
    }

    fn deserialize_newtype_struct<Vis: Visitor<'de>>(self, name: &'static str, visitor: Vis) -> Result<Vis::Value, Self::Error> {
        self.0.deserialize_newtype_struct(name, V(visitor))
    }

    fn deserialize_tuple<Vis: Visitor<'de>>(self, len: usize, visitor: Vis) -> Result<Vis::Value, Self::Error> {
        self.0.deserialize_tuple(len, TupleV { inner: visitor, len })
    }

    fn deserialize_tuple_struct<Vis: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        visitor: Vis,
    ) -> Result<Vis::Value, Self::Error> {
        self.0.deserialize_tuple_struct(name, len, TupleV { inner: visitor, len })
    }

    fn deserialize_struct<Vis: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: Vis,
    ) -> Result<Vis::Value, Self::Error> {
        self.0.deserialize_struct(name, fields, V(visitor))
    }

    fn deserialize_enum<Vis: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: Vis,
    ) -> Result<Vis::Value, Self::Error> {
        self.0.deserialize_enum(name, variants, V(visitor))
    }

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }
}

macro_rules! visit_plain {
    ($($method:ident: $ty:ty),*) => {
        $(
            fn $method<E: de::Error>(self, v: $ty) -> Result<Self::Value, E> {
                self.0.$method(v)
            }
        )*
    };
}

impl<'de, X: Visitor<'de>> Visitor<'de> for V<X> {
    type Value = X::Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.expecting(f)
    }

    visit_plain!(
        visit_bool: bool, visit_i8: i8, visit_i16: i16, visit_i32: i32, visit_i64: i64,
        visit_i128: i128, visit_u8: u8, visit_u16: u16, visit_u32: u32, visit_u64: u64,
        visit_u128: u128, visit_f32: f32, visit_f64: f64, visit_char: char, visit_str: &str,
        visit_borrowed_str: &'de str, visit_string: String, visit_bytes: &[u8],
        visit_borrowed_bytes: &'de [u8], visit_byte_buf: Vec<u8>
    );

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.0.visit_none()
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        self.0.visit_unit()
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        self.0.visit_some(Strict(d))
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        self.0.visit_newtype_struct(Strict(d))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        self.0.visit_seq(Seq(seq))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        self.0.visit_map(Map(map))
    }

    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Self::Value, A::Error> {
        self.0.visit_enum(Enum(data))
    }
}

/// Counts the elements the inner visitor takes.
struct CountingSeq<'a, A> {
    inner: &'a mut A,
    taken: usize,
}

impl<'de, A: SeqAccess<'de>> SeqAccess<'de> for CountingSeq<'_, A> {
    type Error = A::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Self::Error> {
        let v = self.inner.next_element_seed(Seed(seed))?;
        if v.is_some() {
            self.taken += 1;
        }
        Ok(v)
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

impl<'de, X: Visitor<'de>> Visitor<'de> for TupleV<X> {
    type Value = X::Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.inner.expecting(f)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut counting = CountingSeq { inner: &mut seq, taken: 0 };
        let value = self.inner.visit_seq(&mut counting)?;
        let taken = counting.taken;
        let mut extra = 0usize;
        while seq.next_element::<de::IgnoredAny>()?.is_some() {
            extra += 1;
        }
        if extra > 0 {
            return Err(de::Error::custom(format!(
                "invalid length {}, expected exactly {} value{} (a fixed-size array never drops extra values)",
                taken + extra,
                self.len,
                if self.len == 1 { "" } else { "s" }
            )));
        }
        Ok(value)
    }

    // Anything that is not a sequence: the inner visitor's own error /
    // behaviour, with nested values still strict.
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        self.inner.visit_bool(v)
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        self.inner.visit_i64(v)
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        self.inner.visit_u64(v)
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        self.inner.visit_f64(v)
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        self.inner.visit_str(v)
    }
    fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
        self.inner.visit_string(v)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        self.inner.visit_map(Map(map))
    }
}

impl<'de, A: SeqAccess<'de>> SeqAccess<'de> for Seq<A> {
    type Error = A::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Self::Error> {
        self.0.next_element_seed(Seed(seed))
    }

    fn size_hint(&self) -> Option<usize> {
        self.0.size_hint()
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Map<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error> {
        self.0.next_key_seed(Seed(seed))
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, Self::Error> {
        self.0.next_value_seed(Seed(seed))
    }

    fn size_hint(&self) -> Option<usize> {
        self.0.size_hint()
    }
}

impl<'de, A: EnumAccess<'de>> EnumAccess<'de> for Enum<A> {
    type Error = A::Error;
    type Variant = Variant<A::Variant>;

    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, Self::Variant), Self::Error> {
        let (v, variant) = self.0.variant_seed(Seed(seed))?;
        Ok((v, Variant(variant)))
    }
}

impl<'de, A: VariantAccess<'de>> VariantAccess<'de> for Variant<A> {
    type Error = A::Error;

    fn unit_variant(self) -> Result<(), Self::Error> {
        self.0.unit_variant()
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Self::Error> {
        self.0.newtype_variant_seed(Seed(seed))
    }

    fn tuple_variant<Vis: Visitor<'de>>(self, len: usize, visitor: Vis) -> Result<Vis::Value, Self::Error> {
        self.0.tuple_variant(len, TupleV { inner: visitor, len })
    }

    fn struct_variant<Vis: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: Vis,
    ) -> Result<Vis::Value, Self::Error> {
        self.0.struct_variant(fields, V(visitor))
    }
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for Seed<S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        self.0.deserialize(Strict(d))
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    #[derive(Deserialize, Debug, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct T {
        #[serde(default)]
        a: Option<[f32; 3]>,
        #[serde(default)]
        b: Vec<[u8; 2]>,
        #[serde(default)]
        c: Option<Inner>,
        #[serde(default)]
        d: Option<(u32, String)>,
        #[serde(default)]
        e: Option<std::collections::BTreeMap<String, [i32; 2]>>,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    struct Inner {
        p: [f32; 2],
    }

    fn parse(s: &str) -> Result<T, String> {
        super::from_str::<T>(s).map_err(|e| e.to_string())
    }

    #[test]
    fn exact_lengths_pass() {
        let t = parse("a = [1, 2, 3]\nb = [[1, 2], [3, 4]]\nc = { p = [0.5, 1] }\nd = [3, \"x\"]\ne = { k = [1, 2] }").unwrap();
        assert_eq!(t.a, Some([1.0, 2.0, 3.0]));
        assert_eq!(t.b, vec![[1, 2], [3, 4]]);
        assert_eq!(t.c, Some(Inner { p: [0.5, 1.0] }));
        assert_eq!(t.d, Some((3, "x".into())));
        // Plain toml drops the extra value; the strict reader refuses it.
        let lax: T = toml::from_str("a = [1, 2, 3, 4]").unwrap();
        assert_eq!(lax.a, Some([1.0, 2.0, 3.0]));
    }

    #[test]
    fn extra_values_are_errors_at_every_depth() {
        for (text, line) in [
            ("a = [1, 2, 3, 4]", 1),
            ("\nb = [[1, 2], [3, 4, 5]]", 2),
            ("[c]\np = [1, 2, 3]", 2),
            ("d = [3, \"x\", 4]", 1),
            ("[e]\nk = [1, 2, 3]", 2),
        ] {
            let e = parse(text).unwrap_err();
            assert!(e.contains("invalid length") && e.contains("expected exactly"), "{text}: {e}");
            assert!(e.contains(&format!("line {line}")), "{text}: {e}");
        }
        // Too few was and stays an error.
        assert!(parse("a = [1, 2]").unwrap_err().contains("invalid length 2"));
    }

    /// Every shipped scene and fragment that plain toml reads also reads
    /// with exact arrays: no shipped file relied on dropped values.
    #[test]
    fn shipped_scenes_have_exact_arrays() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "toml") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scenes"), &mut files);
        files.sort();
        assert!(files.len() > 300, "{} scene files", files.len());
        let mut bad = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            if toml::from_str::<crate::scene_file::scene::SceneFileDto>(&text).is_ok() {
                if let Err(e) = super::from_str::<crate::scene_file::scene::SceneFileDto>(&text) {
                    bad.push(format!("{}: {e}", f.display()));
                }
            }
            if toml::from_str::<crate::scene_file::include::FragmentDto>(&text).is_ok() {
                if let Err(e) = super::from_str::<crate::scene_file::include::FragmentDto>(&text) {
                    bad.push(format!("{} (fragment): {e}", f.display()));
                }
            }
        }
        assert!(bad.is_empty(), "scenes relying on dropped array values:\n{}", bad.join("\n"));
    }
}
