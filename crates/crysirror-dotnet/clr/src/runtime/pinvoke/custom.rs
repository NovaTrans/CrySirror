//! Forward ICustomMarshaler dispatch. Instances are cached per runtime, managed
//! type and cookie in ordinary traced static storage. No guest object is kept
//! in a process-global unrooted native table.
use super::*;

const CACHE: u32 = 0xf9e4_0001;
const INTERFACE: &str = "System.Runtime.InteropServices.ICustomMarshaler";

#[derive(Clone)]
pub(super) struct CustomPlan {
    ty: TypeHandle,
    cookie: String,
    factory: MethodHandle,
}

pub(super) struct CustomSlot {
    pub marshaler: Value,
    pub pointer: Box<usize>,
    pub reference: Option<ManagedByRef>,
    pub original: Value,
    pub output: bool,
    pub result: bool,
    pub ty: TypeHandle,
}
impl CustomSlot {
    pub fn address(&mut self) -> usize {
        (&mut *self.pointer as *mut usize) as usize
    }
}

fn text(data: &[u8], at: &mut usize) -> Result<String> {
    let first = *data
        .get(*at)
        .ok_or_else(|| invalid("truncated custom marshaler descriptor"))?;
    *at += 1;
    if first == 0xff {
        return Ok(String::new());
    }
    let (mut n, extra) = if first & 0x80 == 0 {
        (u32::from(first), 0)
    } else if first & 0xc0 == 0x80 {
        (u32::from(first & 0x3f), 1)
    } else if first & 0xe0 == 0xc0 {
        (u32::from(first & 0x1f), 3)
    } else {
        return Err(invalid("custom marshaler compressed string"));
    };
    for _ in 0..extra {
        n = (n << 8)
            | u32::from(
                *data
                    .get(*at)
                    .ok_or_else(|| invalid("truncated custom marshaler string length"))?,
            );
        *at += 1;
    }
    let end = at
        .checked_add(n as usize)
        .filter(|n| *n <= data.len())
        .ok_or_else(|| invalid("custom marshaler string extent"))?;
    let value = std::str::from_utf8(&data[*at..end])
        .map_err(|_| invalid("custom marshaler type/cookie UTF-8"))?
        .to_owned();
    *at = end;
    Ok(value)
}

impl Runtime {
    pub(super) fn native_custom_plan(
        &mut self,
        e: &ExternalMethod,
        signature: &TypeSig,
        data: &[u8],
    ) -> Result<CustomPlan> {
        if data.first() != Some(&0x2c) {
            return Err(invalid("custom marshaler descriptor kind"));
        }
        let declared =
            self.resolve_sig(e.assembly, signature, &e.owner.generic_args, &e.method_args)?;
        if self.is_value_type(&declared)?
            || matches!(
                signature,
                TypeSig::Void | TypeSig::Ptr(_) | TypeSig::ByRef(_) | TypeSig::FnPtr(_)
            )
        {
            return Err(managed_error(
                "Custom marshaling is only supported for reference types.",
            ));
        }
        let mut at = 1;
        let _guid = text(data, &mut at)?;
        let _native = text(data, &mut at)?;
        let named = text(data, &mut at)?;
        let cookie = text(data, &mut at)?;
        if at != data.len() || named.is_empty() {
            return Err(invalid("custom marshaler descriptor tail/type"));
        }
        let mut parts = named.split(',');
        let type_name = parts.next().unwrap().trim();
        let assembly_name = parts.next().map(str::trim);
        let mut ty = None;
        if assembly_name.is_none()
            || assembly_name == Some(self.assembly(e.assembly)?.name.as_str())
        {
            ty = self.find_type(e.assembly, type_name).ok();
        }
        if ty.is_none() {
            for (index, assembly) in self.assemblies.iter().enumerate() {
                if assembly_name.is_none() || assembly_name == Some(assembly.name.as_str()) {
                    if let Ok(found) = self.find_type(index, type_name) {
                        ty = Some(found);
                        break;
                    }
                }
            }
        }
        let ty = ty.ok_or_else(|| {
            managed(
                "System.TypeLoadException",
                &format!("Could not load custom marshaler type '{type_name}'."),
            )
        })?;
        let factory = self
            .find_method_by_signature(&ty, "GetInstance", &[TypeHandle::builtin(14)])
            .map_err(|_| {
                managed(
                    "System.ApplicationException",
                    "Custom marshaler must have a static GetInstance(String) method.",
                )
            })?;
        let definition = self
            .assembly(factory.assembly)?
            .method(factory.token)?
            .clone();
        let returned = self.resolve_sig(
            factory.assembly,
            &definition.signature.return_type,
            &[],
            &[],
        )?;
        if definition.signature.has_this || self.base_type_name(&returned)? != INTERFACE {
            return Err(managed("System.ApplicationException","Custom marshaler must have a static GetInstance(String) method returning ICustomMarshaler."));
        }
        Ok(CustomPlan {
            ty,
            cookie,
            factory,
        })
    }

    pub(super) fn native_custom_instance(&mut self, plan: &CustomPlan) -> VmResult<Value> {
        let key = FieldHandle::new(usize::MAX, CACHE, plan.ty.clone());
        let previous = if let Some(Value::Object(array)) = self.statics.get(&key) {
            let ObjectData::Array { elements, .. } = self.heap.get(*array)? else {
                return Err(invalid("custom marshaler cache").into());
            };
            elements.to_vec()
        } else {
            vec![]
        };
        for row in previous.chunks_exact(2) {
            if String::from_utf16_lossy(&self.string_value(&row[0])?) == plan.cookie {
                return Ok(row[1].clone());
            }
        }
        self.statics
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let cookie = Value::Object(self.string(&plan.cookie)?);
        self.transient_roots.push(cookie.clone());
        let instance = self
            .invoke_target(
                CallTarget::Managed(plan.factory.clone()),
                vec![cookie.clone()],
            )?
            .ok_or_else(|| invalid("custom marshaler GetInstance returned void"))?;
        if matches!(instance, Value::Null) {
            return Err(
                managed("System.ApplicationException", "GetInstance returned null.").into(),
            );
        }
        let interface = self.builtin_type(INTERFACE);
        if !self.assignable(&instance, &interface)? {
            return Err(managed(
                "System.InvalidCastException",
                "GetInstance did not return ICustomMarshaler.",
            )
            .into());
        }
        self.transient_roots.push(instance.clone());
        let mut values = previous;
        values.push(cookie);
        values.push(instance.clone());
        let array = self.heap.allocate(ObjectData::Array {
            element_type: TypeHandle::builtin(28),
            lengths: vec![values.len()],
            lower_bounds: vec![0],
            elements: values.into(),
        })?;
        self.statics.insert(key, Value::Object(array));
        Ok(instance)
    }

    pub(super) fn native_custom_invoke(
        &mut self,
        receiver: &Value,
        name: &str,
        arg: Value,
    ) -> VmResult<Option<Value>> {
        let (parameter, result) = match name {
            "MarshalManagedToNative" => (TypeSig::Object, TypeSig::I),
            "MarshalNativeToManaged" => (TypeSig::I, TypeSig::Object),
            "CleanUpNativeData" => (TypeSig::I, TypeSig::Void),
            "CleanUpManagedData" => (TypeSig::Object, TypeSig::Void),
            _ => return Err(invalid("custom marshaler dispatch name").into()),
        };
        let owner = self.builtin_type(INTERFACE);
        let method = ExternalMethod {
            owner,
            name: name.into(),
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                calling_convention: 0,
                sentinel: None,
                params: vec![parameter],
                return_type: result,
            },
        };
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), receiver)?;
        self.invoke_target(target, vec![receiver.clone(), arg])
    }

    pub(super) fn native_custom_cleanup(&mut self, slot: &CustomSlot) -> VmResult<()> {
        if *slot.pointer == 0 {
            return Ok(());
        }
        match self.native_custom_invoke(
            &slot.marshaler,
            "CleanUpNativeData",
            Value::NativeInt(*slot.pointer as isize),
        ) {
            // CoreCLR CustomMarshalerCleanupNative catches managed exceptions
            // from cleanup and continues with the remaining cleanup worklist.
            Err(Trap::Exception(_))
            | Err(Trap::Error(Error::Managed { .. }))
            | Err(Trap::Error(Error::ManagedObject(_))) => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Ok(()),
        }
    }
}

fn managed_error(message: &str) -> Error {
    managed(
        "System.Runtime.InteropServices.MarshalDirectiveException",
        message,
    )
}
