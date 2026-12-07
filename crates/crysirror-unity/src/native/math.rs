// SPDX-License-Identifier: MPL-2.0
//! Unity value types (`Vector3`, `Quaternion`, `Color`, `Rect`, `Matrix4x4`,
//! …) exchanged with internal calls. Layouts come from the loaded UnityEngine
//! assemblies: instance fields in declaration order.
use crysirror_dotnet::clr::{
    Error, Runtime, TypeHandle, Value,
    value::{FieldHandle, ManagedByRef, StructValue},
};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use std::collections::HashMap;
use std::sync::Mutex;

pub(crate) type R<T> = Result<T, Error>;

#[derive(Clone)]
pub(crate) struct Layout {
    pub ty: TypeHandle,
    pub fields: Vec<FieldHandle>,
}

#[derive(Default)]
pub(crate) struct Layouts(Mutex<HashMap<String, Layout>>);

pub(crate) fn host(message: impl Into<String>) -> Error {
    Error::Host(message.into())
}

impl Layouts {
    pub fn get(&self, vm: &mut Runtime, name: &str) -> R<Layout> {
        if let Some(l) = self.0.lock().map_err(|_| host("layout lock"))?.get(name) {
            return Ok(l.clone());
        }
        let ty = crate::player_resources::managed_type(vm, name, None)
            .map_err(|e| host(format!("{e:#}")))?;
        let mut fields = vm.instance_fields(&ty)?;
        // Color32's explicit layout overlays `rgba` on r, g, b, a.
        if name == "UnityEngine.Color32" {
            let mut named = Vec::new();
            for f in &fields {
                named.push((vm.assembly(f.assembly)?.field(f.token)?.name.clone(), f.clone()));
            }
            fields = ["r", "g", "b", "a"]
                .iter()
                .filter_map(|n| named.iter().find(|(m, _)| m == n).map(|(_, f)| f.clone()))
                .collect();
        }
        let layout = Layout { ty, fields };
        self.0
            .lock()
            .map_err(|_| host("layout lock"))?
            .insert(name.to_owned(), layout.clone());
        Ok(layout)
    }

    /// Components of a struct value (or a byref to one), as numbers.
    pub fn read(&self, vm: &mut Runtime, name: &str, value: &Value) -> R<Vec<f32>> {
        let layout = self.get(vm, name)?;
        let value = match value {
            Value::ByRef(r) => vm.read_byref(r)?,
            other => other.clone(),
        };
        let s = match &value {
            Value::Struct(s) => s,
            Value::Null => return Err(host(format!("null {name}"))),
            other => return Err(host(format!("expected {name}, got {}", other.kind()))),
        };
        layout
            .fields
            .iter()
            .map(|f| match s.fields.get(f) {
                Some(Value::F32(v)) => Ok(*v),
                Some(Value::F64(v)) => Ok(*v as f32),
                Some(Value::I32(v)) => Ok(*v as f32),
                Some(Value::I64(v)) => Ok(*v as f32),
                None => Ok(0.0),
                Some(other) => Err(host(format!("{name} component {}", other.kind()))),
            })
            .collect()
    }

    /// A struct value from numeric components; integer fields round.
    pub fn make(&self, vm: &mut Runtime, name: &str, values: &[f32]) -> R<Value> {
        let layout = self.get(vm, name)?;
        let mut s = match vm.default_value(&layout.ty)? {
            Value::Struct(s) => *s,
            _ => StructValue::new(layout.ty.clone()),
        };
        if name == "UnityEngine.Color32" {
            let packed = values.iter().take(4).enumerate().fold(0u32, |acc, (i, v)| acc | (u32::from(v.round().clamp(0.0, 255.0) as u8) << (8 * i)));
            let all = vm.instance_fields(&layout.ty)?;
            for f in all {
                if vm.assembly(f.assembly)?.field(f.token)?.name == "rgba" {
                    s.fields.insert(f, Value::I32(packed as i32));
                }
            }
        }
        for (f, v) in layout.fields.iter().zip(values) {
            let sig = vm.assembly(f.assembly)?.field(f.token)?.ty.clone();
            use crysirror_dotnet::clr::metadata::TypeSig;
            let value = match sig {
                TypeSig::R4 => Value::F32(*v),
                TypeSig::R8 => Value::F64(f64::from(*v)),
                TypeSig::I8 | TypeSig::U8 => Value::I64(*v as i64),
                _ => Value::I32(v.round() as i32),
            };
            s.fields.insert(f.clone(), value);
        }
        Ok(Value::Struct(Box::new(s)))
    }

    pub fn write(&self, vm: &mut Runtime, name: &str, out: &Value, values: &[f32]) -> R<()> {
        let v = self.make(vm, name, values)?;
        match out {
            Value::ByRef(r) => vm.write_byref(r, v),
            _ => Err(host(format!("{name} output requires a byref"))),
        }
    }

    pub fn vec2(&self, vm: &mut Runtime, v: &Value) -> R<Vec2> {
        let c = self.read(vm, "UnityEngine.Vector2", v)?;
        Ok(Vec2::new(c[0], c[1]))
    }
    pub fn vec3(&self, vm: &mut Runtime, v: &Value) -> R<Vec3> {
        let c = self.read(vm, "UnityEngine.Vector3", v)?;
        Ok(Vec3::new(c[0], c[1], c[2]))
    }
    pub fn vec4(&self, vm: &mut Runtime, v: &Value) -> R<Vec4> {
        let c = self.read(vm, "UnityEngine.Vector4", v)?;
        Ok(Vec4::new(c[0], c[1], c[2], c[3]))
    }
    pub fn quat(&self, vm: &mut Runtime, v: &Value) -> R<Quat> {
        let c = self.read(vm, "UnityEngine.Quaternion", v)?;
        Ok(Quat::from_xyzw(c[0], c[1], c[2], c[3]))
    }
    pub fn color(&self, vm: &mut Runtime, v: &Value) -> R<[f32; 4]> {
        let c = self.read(vm, "UnityEngine.Color", v)?;
        Ok([c[0], c[1], c[2], c[3]])
    }
    /// `Rect` as x, y, width, height.
    pub fn rect(&self, vm: &mut Runtime, v: &Value) -> R<[f32; 4]> {
        let c = self.read(vm, "UnityEngine.Rect", v)?;
        Ok([c[0], c[1], c[2], c[3]])
    }
    pub fn mat4(&self, vm: &mut Runtime, v: &Value) -> R<Mat4> {
        let c = self.read(vm, "UnityEngine.Matrix4x4", v)?;
        // Fields are declared m00, m10, m20, m30, m01, …: column-major.
        Ok(Mat4::from_cols_slice(&c[..16]))
    }

    pub fn put_vec2(&self, vm: &mut Runtime, out: &Value, v: Vec2) -> R<()> {
        self.write(vm, "UnityEngine.Vector2", out, &v.to_array())
    }
    pub fn put_vec3(&self, vm: &mut Runtime, out: &Value, v: Vec3) -> R<()> {
        self.write(vm, "UnityEngine.Vector3", out, &v.to_array())
    }
    pub fn put_vec4(&self, vm: &mut Runtime, out: &Value, v: Vec4) -> R<()> {
        self.write(vm, "UnityEngine.Vector4", out, &v.to_array())
    }
    pub fn put_quat(&self, vm: &mut Runtime, out: &Value, q: Quat) -> R<()> {
        self.write(vm, "UnityEngine.Quaternion", out, &q.to_array())
    }
    pub fn put_color(&self, vm: &mut Runtime, out: &Value, c: [f32; 4]) -> R<()> {
        self.write(vm, "UnityEngine.Color", out, &c)
    }
    pub fn put_rect(&self, vm: &mut Runtime, out: &Value, r: [f32; 4]) -> R<()> {
        self.write(vm, "UnityEngine.Rect", out, &r)
    }
    pub fn put_mat4(&self, vm: &mut Runtime, out: &Value, m: Mat4) -> R<()> {
        self.write(vm, "UnityEngine.Matrix4x4", out, &m.to_cols_array())
    }
    pub fn new_vec3(&self, vm: &mut Runtime, v: Vec3) -> R<Value> {
        self.make(vm, "UnityEngine.Vector3", &v.to_array())
    }
    pub fn new_vec2(&self, vm: &mut Runtime, v: Vec2) -> R<Value> {
        self.make(vm, "UnityEngine.Vector2", &v.to_array())
    }
    pub fn new_quat(&self, vm: &mut Runtime, q: Quat) -> R<Value> {
        self.make(vm, "UnityEngine.Quaternion", &q.to_array())
    }
    pub fn new_color(&self, vm: &mut Runtime, c: [f32; 4]) -> R<Value> {
        self.make(vm, "UnityEngine.Color", &c)
    }
    pub fn new_rect(&self, vm: &mut Runtime, r: [f32; 4]) -> R<Value> {
        self.make(vm, "UnityEngine.Rect", &r)
    }
}

/// Write a scalar through an `out`/`ref` argument.
pub(crate) fn put(vm: &mut Runtime, out: &Value, v: Value) -> R<()> {
    match out {
        Value::ByRef(r) => vm.write_byref(r, v),
        _ => Err(host("scalar output requires a byref")),
    }
}

pub(crate) fn f32_arg(v: &Value) -> R<f32> {
    match v {
        Value::F32(f) => Ok(*f),
        Value::F64(f) => Ok(*f as f32),
        Value::I32(i) => Ok(*i as f32),
        other => Err(host(format!("expected float32, got {}", other.kind()))),
    }
}

pub(crate) fn bool_arg(v: &Value) -> R<bool> {
    Ok(v.as_i32()? != 0)
}

pub(crate) fn boolean(b: bool) -> Option<Value> {
    Some(Value::I32(i32::from(b)))
}

/// Deref a byref argument to its value (other values pass through).
pub(crate) fn deref(vm: &Runtime, v: &Value) -> R<Value> {
    match v {
        Value::ByRef(r) => vm.read_byref(r),
        other => Ok(other.clone()),
    }
}

pub(crate) fn byref(v: &Value) -> R<&ManagedByRef> {
    match v {
        Value::ByRef(r) => Ok(r),
        _ => Err(host("expected a byref argument")),
    }
}
