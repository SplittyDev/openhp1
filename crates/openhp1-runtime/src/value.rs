use rustc_hash::FxHashMap;

/// The members of a struct value by name.
pub type StructFields = FxHashMap<String, Value>;

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    None,
    Byte(u8),
    Int(i32),
    Float(f32),
    Bool(bool),
    String(String),
    Name(i32),
    NameText(String),
    Object(i32),
    Vector([f32; 3]),
    Rotator([i32; 3]),
    Struct(StructFields),
    Array(Vec<Value>),
}

impl Value {
    /// Reports whether two values hold the same data. Unlike `==`, a float
    /// compares by its bits, so an unchanged NaN stays identical to itself.
    pub(crate) fn is_identical(&self, other: &Self) -> bool {
        let floats = |left: &[f32], right: &[f32]| {
            left.iter()
                .zip(right)
                .all(|(left, right)| left.to_bits() == right.to_bits())
        };
        match (self, other) {
            (Self::Float(left), Self::Float(right)) => left.to_bits() == right.to_bits(),
            (Self::Vector(left), Self::Vector(right)) => floats(left, right),
            (Self::Struct(left), Self::Struct(right)) => {
                left.len() == right.len()
                    && left.iter().all(|(name, left)| {
                        right
                            .get(name)
                            .is_some_and(|right| left.is_identical(right))
                    })
            }
            (Self::Array(left), Self::Array(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| left.is_identical(right))
            }
            (left, right) => left == right,
        }
    }

    /// Compares two struct values as `UStruct::StructCompare` does: member
    /// by member with each property's `Identical`, where floats compare by
    /// value and strings ignore case (`appStricmp`).
    pub(crate) fn struct_identical(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Float(left), Self::Float(right)) => left == right,
            (Self::Vector(left), Self::Vector(right)) => left == right,
            (Self::String(left), Self::String(right)) => left.eq_ignore_ascii_case(right),
            (Self::Struct(left), Self::Struct(right)) => {
                left.len() == right.len()
                    && left.iter().all(|(name, left)| {
                        right
                            .get(name)
                            .is_some_and(|right| left.struct_identical(right))
                    })
            }
            (Self::Array(left), Self::Array(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| left.struct_identical(right))
            }
            (left, right) => left == right,
        }
    }

    pub(crate) fn truthy(&self) -> Result<bool> {
        match self {
            Self::None | Self::Object(0) => Ok(false),
            Self::Bool(value) => Ok(*value),
            Self::Byte(value) => Ok(*value != 0),
            Self::Int(value) | Self::Name(value) | Self::Object(value) => Ok(*value != 0),
            Self::NameText(value) => Ok(!value.eq_ignore_ascii_case("None")),
            Self::Float(value) => Ok(*value != 0.0),
            Self::String(value) => Ok(!value.is_empty()),
            value => Err(Error::Type {
                expected: "boolean-compatible",
                actual: value.kind(),
            }),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Byte(_) => "byte",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Bool(_) => "bool",
            Self::String(_) => "string",
            Self::Name(_) | Self::NameText(_) => "name",
            Self::Object(_) => "object",
            Self::Vector(_) => "vector",
            Self::Rotator(_) => "rotator",
            Self::Struct(_) => "struct",
            Self::Array(_) => "array",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_values_include_unchanged_nan_floats() {
        assert!(Value::Float(f32::NAN).is_identical(&Value::Float(f32::NAN)));
        assert!(
            Value::Vector([f32::NAN, 1.0, 2.0]).is_identical(&Value::Vector([f32::NAN, 1.0, 2.0]))
        );
        assert!(
            Value::Array(vec![Value::Float(f32::NAN)])
                .is_identical(&Value::Array(vec![Value::Float(f32::NAN)]))
        );
        assert!(!Value::Float(0.0).is_identical(&Value::Float(-0.0)));
        assert!(!Value::Float(1.0).is_identical(&Value::Float(2.0)));
        assert!(!Value::Int(1).is_identical(&Value::Float(1.0)));
    }
}
