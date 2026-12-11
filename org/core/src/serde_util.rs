//! Patch fields use `Option<Option<T>>`: missing = leave alone, `null` =
//! clear, a value = set. Serde maps JSON `null` to the *outer* `None` by
//! default, which would make "clear" impossible from the UI, so patch fields
//! use `#[serde(default, deserialize_with = "double_option")]`.

use serde::{Deserialize, Deserializer};

/// Deserialize a patch field: missing → `None`, `null` → `Some(None)`, value → `Some(Some(v))`.
pub fn double_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[cfg(test)]
mod tests {
    use super::double_option;
    use serde::Deserialize;

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Patch {
        #[serde(deserialize_with = "double_option")]
        field: Option<Option<String>>,
    }

    #[test]
    fn missing_null_and_value_are_three_different_things() {
        assert_eq!(serde_json::from_str::<Patch>("{}").unwrap().field, None);
        assert_eq!(
            serde_json::from_str::<Patch>(r#"{"field": null}"#)
                .unwrap()
                .field,
            Some(None)
        );
        assert_eq!(
            serde_json::from_str::<Patch>(r#"{"field": "x"}"#)
                .unwrap()
                .field,
            Some(Some("x".into()))
        );
    }
}
