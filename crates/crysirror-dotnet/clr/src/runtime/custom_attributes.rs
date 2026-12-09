//! Custom-attribute metadata, construction and inheritance. Guest constructors
//! and property setters execute ordinary managed IL; all descriptors and
//! values retained across callbacks live in traced objects or explicit roots.
use super::*;
use crate::metadata::{
    AttributeType, AttributeValue, AttributeValueData, CustomAttribute, DecodedCustomAttribute,
    NamedAttributeArgument,
};

mod data;
mod instantiate;
mod intrinsic;
mod pseudo;
mod reflection;
#[cfg(test)]
mod tests;
mod type_names;

const CAD: &str = "System.Reflection.CustomAttributeData";
const TYPED: &str = "System.Reflection.CustomAttributeTypedArgument";
const NAMED: &str = "System.Reflection.CustomAttributeNamedArgument";
const ATTRIBUTE: &str = "System.Attribute";
const USAGE: &str = "System.AttributeUsageAttribute";
const META_ASSEMBLY: u32 = 0xfbd1_0001;
const META_TOKEN: u32 = 0xfbd1_0002;
const DECLARING_TYPE: u32 = 0xfbd1_0003;
const TARGET_METHOD: u32 = 0xfbd1_0004;
const PARAM_SEQUENCE: u32 = 0xfbd1_0005;
const ARG_TYPE: u32 = 0xfbd1_0010;
const ARG_VALUE: u32 = 0xfbd1_0011;
const NAMED_MEMBER: u32 = 0xfbd1_0012;
const NAMED_VALUE: u32 = 0xfbd1_0013;
const CAD_CTOR: u32 = 0xfbd1_0020;
const CAD_TYPE: u32 = 0xfbd1_0021;
const CAD_FIXED: u32 = 0xfbd1_0022;
const CAD_NAMED: u32 = 0xfbd1_0023;
const INTRINSIC_FIRST: u32 = 0xfbd1_0100;
const SYNTHETIC_PARAMETERS: u32 = 0xfbd1_0024;

pub(crate) fn is_value_type(name: &str) -> bool {
    matches!(name, TYPED | NAMED | "System.AttributeTargets")
}

pub(crate) fn parent(name: &str) -> Option<&'static str> {
    Some(match name {
        TYPED | NAMED => "System.ValueType",
        "System.AttributeTargets" => "System.Enum",
        "System.Reflection.CustomAttributeFormatException" => "System.FormatException",
        "System.Reflection.PropertyInfo" | "System.Reflection.EventInfo" | "System.Reflection.FieldInfo" => {
            "System.Reflection.MemberInfo"
        }
        "System.Reflection.Emit.FieldBuilder" => "System.Reflection.FieldInfo",
        "System.Reflection.ConstructorInfo" | "System.Reflection.MethodInfo" => {
            "System.Reflection.MethodBase"
        }
        "System.Reflection.MethodBase" => "System.Reflection.MemberInfo",
        "System.Runtime.InteropServices.MarshalAsAttribute"
        | "System.Runtime.InteropServices.DllImportAttribute" => ATTRIBUTE,
        ATTRIBUTE => "System.Object",
        name if intrinsic::known_attribute(name) => ATTRIBUTE,
        _ => return None,
    })
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "custom attribute/reflection member {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn format_error(message: &str) -> Error {
    managed("System.Reflection.CustomAttributeFormatException", message)
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn decode_error(error: Error) -> Error {
    match error {
        Error::BadImage(message) => format_error(&message),
        Error::TypeLoad(message) => managed("System.TypeLoadException", &message),
        other => other,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AttributeTarget {
    assembly: usize,
    token: u32,
    owner: Option<TypeHandle>,
    method: Option<MethodHandle>,
    sequence: Option<u16>,
}

#[derive(Clone)]
struct AttributeConstructor {
    target: CallTarget,
    owner: TypeHandle,
    parameters: Vec<TypeHandle>,
    shapes: Vec<AttributeType>,
}

#[derive(Clone)]
enum NamedMember {
    Field(FieldHandle, TypeHandle),
    Property(TypeHandle, u32, TypeHandle),
    Intrinsic(TypeHandle, String, TypeHandle, bool),
}

impl Runtime {
    pub(crate) fn custom_attributes_default(&mut self, ty: &TypeHandle) -> Option<Result<Value>> {
        if !ty.is_builtin() {
            return None;
        }
        let name = self.base_type_name(ty).ok()?;
        if name == "System.AttributeTargets" {
            return Some(Ok(Value::I32(0)));
        }
        if !matches!(name.as_str(), TYPED | NAMED) {
            return None;
        }
        Some((|| {
            let mut value = StructValue::new(ty.clone());
            if name == TYPED {
                value.fields.insert(field(ty, ARG_TYPE), Value::Null);
                value.fields.insert(field(ty, ARG_VALUE), Value::Null);
            } else {
                let typed = self.builtin_type(TYPED);
                value.fields.insert(field(ty, NAMED_MEMBER), Value::Null);
                let typed = self.custom_attributes_default(&typed).unwrap()?;
                value.fields.insert(field(ty, NAMED_VALUE), typed);
            }
            Ok(Value::Struct(Box::new(value)))
        })())
    }

    fn ca_get(&self, value: &Value, token: u32) -> Result<Value> {
        let value = self.deref(value)?;
        let (ty, fields) = match &value {
            Value::Struct(record) => (&record.ty, &record.fields),
            Value::Object(object) => match self.heap.get(*object)? {
                ObjectData::Instance { ty, fields } => (ty, fields),
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => (&record.ty, &record.fields),
                _ => return Err(argument("expected custom-attribute descriptor")),
            },
            _ => return Err(argument("expected custom-attribute descriptor")),
        };
        fields
            .get(&field(ty, token))
            .cloned()
            .ok_or_else(|| invalid("missing custom-attribute descriptor field"))
    }

    fn ca_put(&mut self, receiver: &Value, token: u32, value: Value) -> Result<()> {
        let mut current = self.deref(receiver)?;
        match &mut current {
            Value::Struct(record) => {
                record.fields.insert(field(&record.ty, token), value);
            }
            Value::Object(object) => {
                match self.heap.get_mut(*object)? {
                    ObjectData::Instance { ty, fields } => {
                        fields.insert(field(ty, token), value);
                    }
                    ObjectData::Boxed {
                        value: Value::Struct(record),
                        ..
                    } => {
                        record.fields.insert(field(&record.ty, token), value);
                    }
                    _ => return Err(argument("expected attribute instance")),
                }
                return Ok(());
            }
            _ => return Err(argument("expected attribute value receiver")),
        }
        if let Value::ByRef(reference) = receiver {
            self.write_byref(reference, current)
        } else {
            Err(invalid(
                "custom attribute value type requires addressable receiver",
            ))
        }
    }

    fn ca_instance(&mut self, name: &str, values: &[(u32, Value)]) -> Result<Value> {
        let ty = self.builtin_type(name);
        let fields = values
            .iter()
            .map(|(token, value)| (field(&ty, *token), value.clone()))
            .collect();
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields })?,
        ))
    }

    fn ca_type(&mut self, name: &str, args: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (args.to_vec()).into();
        ty
    }

    fn ca_match(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        has_this: bool,
        parameters: &[TypeHandle],
        result: &TypeHandle,
        arity: usize,
    ) -> bool {
        e.signature.has_this == has_this
            && !e.signature.explicit_this
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.generic_arity as usize == arity
            && (e.assembly == usize::MAX || e.method_args.len() == arity)
            && e.owner.generic_args.is_empty()
            && e.signature.params.len() == parameters.len()
            && args.len() == parameters.len() + usize::from(has_this)
            && e.signature
                .params
                .iter()
                .zip(parameters)
                .all(|(sig, ty)| self.ca_signature_shape(e, sig, ty))
            && self.ca_signature_shape(e, &e.signature.return_type, result)
    }

    fn ca_signature_shape(
        &mut self,
        e: &ExternalMethod,
        sig: &TypeSig,
        expected: &TypeHandle,
    ) -> bool {
        if self
            .resolve_sig(e.assembly, sig, &[], &e.method_args)
            .ok()
            .as_ref()
            != Some(expected)
        {
            return false;
        }
        match sig {
            TypeSig::Class(_) => self.is_value_type(expected) == Ok(false),
            TypeSig::ValueType(_) => self.is_value_type(expected) == Ok(true),
            TypeSig::GenericInst {
                is_value_type,
                args,
                ..
            } => {
                self.is_value_type(expected) == Ok(*is_value_type)
                    && args.len() == expected.generic_args.len()
                    && args
                        .iter()
                        .zip(&expected.generic_args)
                        .all(|(a, t)| self.ca_signature_shape(e, a, t))
            }
            TypeSig::SzArray(inner) => {
                self.compound_elements
                    .get(expected)
                    .cloned()
                    .is_some_and(|(element, kind)| {
                        kind == CompoundTypeKind::Vector
                            && self.ca_signature_shape(e, inner, &element)
                    })
            }
            TypeSig::Modified { .. } | TypeSig::Pinned(_) => false,
            _ => true,
        }
    }

    fn ca_work(&mut self) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("attribute work overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit("attribute execution budget exhausted".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }

    fn ca_readonly(&mut self, element: TypeHandle, values: Vec<Value>) -> VmResult<Value> {
        let array = Value::Object(self.make_array(element.clone(), values)?);
        if self.array_elements(&array)?.is_empty() {
            return Ok(array);
        }
        let mark = self.transient_roots.len();
        self.transient_roots.push(array.clone());
        let result = (|| {
            let ty = self.ca_type(
                "System.Collections.ObjectModel.ReadOnlyCollection`1",
                &[element.clone()],
            );
            let object = Value::Object(self.new_object(&ty)?);
            self.transient_roots.push(object.clone());
            let list = self.ca_type("System.Collections.Generic.IList`1", &[element]);
            let call = ExternalMethod {
                owner: ty,
                name: ".ctor".into(),
                assembly: usize::MAX,
                method_token: None,
                method_args: vec![list, TypeHandle::builtin(1)],
                signature: MethodSig {
                    has_this: true,
                    explicit_this: false,
                    generic_arity: 0,
                    params: vec![TypeSig::MVar(0)],
                    return_type: TypeSig::MVar(1),
                    calling_convention: 0,
                    sentinel: None,
                },
            };
            self.call_external(&call, &[object.clone(), array])?;
            Ok(object)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(crate) fn custom_attributes_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let data = matches!(owner.as_str(), CAD | TYPED | NAMED);
        let intrinsic = owner == ATTRIBUTE || intrinsic::known_attribute(&owner);
        let query = matches!(
            e.name.as_str(),
            "GetCustomAttributes"
                | "GetCustomAttribute"
                | "GetCustomAttributesData"
                | "get_CustomAttributes"
                | "IsDefined"
        ) && matches!(
            owner.as_str(),
            "System.Type"
                | "System.RuntimeType"
                | "System.Reflection.TypeInfo"
                | "System.Reflection.MemberInfo"
                | "System.Reflection.MethodBase"
                | "System.Reflection.MethodInfo"
                | "System.Reflection.ConstructorInfo"
                | "System.Reflection.FieldInfo"
                | "System.Reflection.PropertyInfo"
                | "System.Reflection.EventInfo"
                | "System.Reflection.ParameterInfo"
                | "System.Reflection.Assembly"
                | "System.Reflection.RuntimeAssembly"
                | "System.Reflection.Module"
                | "System.Reflection.ICustomAttributeProvider"
                | "System.Reflection.CustomAttributeExtensions"
        );
        let reflection = self.ca_reflection_applies(e, args, &owner);
        if !data && !intrinsic && !query && !reflection {
            return None;
        }
        Some((|| {
            let mark = self.transient_roots.len();
            self.transient_roots.extend_from_slice(args);
            let result = if data {
                self.ca_data_call(e, args, &owner)
            } else if query || owner == ATTRIBUTE && !e.signature.has_this {
                self.ca_query_call(e, args, &owner)
            } else if intrinsic {
                self.ca_intrinsic_call(e, args, &owner)
            } else {
                self.ca_reflection_call(e, args, &owner)
            };
            self.transient_roots.truncate(mark);
            result
        })())
    }
}
