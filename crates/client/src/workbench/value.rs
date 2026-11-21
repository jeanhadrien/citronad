//! Reading, writing and exporting the fields of a reflected params struct.
//! Pure over `bevy::reflect`: no egui, no world, so tests need neither.
//!
//! Supported leaves are `f32`, `f64`, `u16`, `u32`, `i32`, `usize` and `bool`;
//! a nested struct is walked into, and a field name may be a dotted path
//! (`physics.base_speed`) into one. Everything else is read-only (shown, never
//! edited or exported).

use std::fmt;

use bevy::reflect::{PartialReflect, ReflectMut, ReflectRef};

use super::Entry;

/// An editable leaf value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scalar {
    F32(f32),
    F64(f64),
    U16(u16),
    U32(u32),
    I32(i32),
    Usize(usize),
    Bool(bool),
}

impl Scalar {
    /// The scalar behind `value`, if it is one of the supported types.
    pub fn read(value: &dyn PartialReflect) -> Option<Scalar> {
        if let Some(v) = value.try_downcast_ref::<f32>() {
            Some(Scalar::F32(*v))
        } else if let Some(v) = value.try_downcast_ref::<f64>() {
            Some(Scalar::F64(*v))
        } else if let Some(v) = value.try_downcast_ref::<u16>() {
            Some(Scalar::U16(*v))
        } else if let Some(v) = value.try_downcast_ref::<u32>() {
            Some(Scalar::U32(*v))
        } else if let Some(v) = value.try_downcast_ref::<i32>() {
            Some(Scalar::I32(*v))
        } else if let Some(v) = value.try_downcast_ref::<usize>() {
            Some(Scalar::Usize(*v))
        } else {
            value.try_downcast_ref::<bool>().map(|v| Scalar::Bool(*v))
        }
    }

    /// Store into `target`; false when `target` is not this scalar's type.
    pub fn write(self, target: &mut dyn PartialReflect) -> bool {
        match self {
            Scalar::F32(v) => set(target, v),
            Scalar::F64(v) => set(target, v),
            Scalar::U16(v) => set(target, v),
            Scalar::U32(v) => set(target, v),
            Scalar::I32(v) => set(target, v),
            Scalar::Usize(v) => set(target, v),
            Scalar::Bool(v) => set(target, v),
        }
    }
}

fn set<T: 'static>(target: &mut dyn PartialReflect, value: T) -> bool {
    match target.try_downcast_mut::<T>() {
        Some(slot) => {
            *slot = value;
            true
        }
        None => false,
    }
}

impl fmt::Display for Scalar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scalar::F32(v) => write!(f, "{v}"),
            Scalar::F64(v) => write!(f, "{v}"),
            Scalar::U16(v) => write!(f, "{v}"),
            Scalar::U32(v) => write!(f, "{v}"),
            Scalar::I32(v) => write!(f, "{v}"),
            Scalar::Usize(v) => write!(f, "{v}"),
            Scalar::Bool(v) => write!(f, "{v}"),
        }
    }
}

/// The path of an exposed field name: `physics.base_speed` is two steps.
pub fn path_of(field: &str) -> Vec<String> {
    field.split('.').map(str::to_owned).collect()
}

/// The field at `path` (struct field names, outermost first).
pub fn resolve<'a>(
    root: &'a dyn PartialReflect,
    path: &[String],
) -> Option<&'a dyn PartialReflect> {
    let mut at = root;
    for name in path {
        match at.reflect_ref() {
            ReflectRef::Struct(s) => at = s.field(name)?,
            _ => return None,
        }
    }
    Some(at)
}

/// Mutable form of [`resolve`].
pub fn resolve_mut<'a>(
    root: &'a mut dyn PartialReflect,
    path: &[String],
) -> Option<&'a mut dyn PartialReflect> {
    let mut at = root;
    for name in path {
        match at.reflect_mut() {
            ReflectMut::Struct(s) => at = s.field_mut(name)?,
            _ => return None,
        }
    }
    Some(at)
}

/// Every non-struct field under `value`, with its path below `prefix`.
fn leaves<'a>(
    value: &'a dyn PartialReflect,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, &'a dyn PartialReflect)>,
) {
    if let ReflectRef::Struct(s) = value.reflect_ref() {
        for i in 0..s.field_len() {
            let (Some(name), Some(field)) = (s.name_at(i), s.field_at(i)) else {
                continue;
            };
            prefix.push(name.to_owned());
            leaves(field, prefix, out);
            prefix.pop();
        }
    } else {
        out.push((prefix.clone(), value));
    }
}

/// `file: CONST old -> new` for every exposed scalar of `entry` that differs
/// from the default (a nested field is `CONST.sub`). Empty when nothing
/// changed.
pub fn export_entry(current: &dyn PartialReflect, entry: &Entry) -> Vec<String> {
    let mut lines = Vec::new();
    for spec in &entry.fields {
        let root = path_of(spec.field);
        let Some(now) = resolve(current, &root) else {
            continue;
        };
        let mut found = Vec::new();
        leaves(now, &mut root.clone(), &mut found);
        for (path, value) in found {
            let (Some(new), Some(old)) = (
                Scalar::read(value),
                resolve(entry.default.as_partial_reflect(), &path).and_then(Scalar::read),
            ) else {
                continue;
            };
            if new.to_string() == old.to_string() {
                continue;
            }
            let sub: String = path[root.len()..].iter().map(|p| format!(".{p}")).collect();
            lines.push(format!(
                "{}: {}{sub} {old} -> {new}",
                entry.file, spec.konst
            ));
        }
    }
    lines
}
