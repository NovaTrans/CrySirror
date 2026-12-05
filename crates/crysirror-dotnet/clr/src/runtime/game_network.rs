//! Read-only link-layer addresses granted to an embedded game domain. The
//! snapshot has no system enumeration routine, socket, DNS or packet access.
use super::*;

const NETWORK: &str = "System.Net.NetworkInformation.NetworkInterface";
const PHYSICAL: &str = "System.Net.NetworkInformation.PhysicalAddress";

pub(super) struct Link {
    adapter: RootedObject,
    address: RootedObject,
    bytes: Vec<u8>,
}

impl Runtime {
    /// Supply this game's visible interfaces in host-defined enumeration order.
    /// An explicit empty snapshot models an isolated network namespace. A domain
    /// without a snapshot has no permission to query interfaces.
    pub fn set_game_network_interfaces(&mut self, addresses: Vec<Vec<u8>>) -> Result<()> {
        if !self.game_host || self.game_links.is_some() {
            return Err(Error::Host(
                "network view requires an unconfigured game domain".into(),
            ));
        }
        let interface = self.builtin_type(NETWORK);
        let physical = self.builtin_type(PHYSICAL);
        self.heap
            .check_array_allocation_for_type(&interface, addresses.len(), 1, &Value::Null)?;
        let mut links = Vec::with_capacity(addresses.len());
        for bytes in addresses {
            self.heap.check_array_allocation_for_type(
                &TypeHandle::builtin(5),
                bytes.len(),
                1,
                &Value::I32(0),
            )?;
            let object = self.heap.allocate(ObjectData::Instance {
                ty: interface.clone(),
                fields: crate::value::FieldMap::new(),
            })?;
            let adapter = self.root(object)?;
            let object = self.heap.allocate(ObjectData::Instance {
                ty: physical.clone(),
                fields: crate::value::FieldMap::new(),
            })?;
            links.push(Link {
                adapter,
                address: self.root(object)?,
                bytes,
            });
        }
        self.game_links = Some(links);
        Ok(())
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin()
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || !e.signature.params.is_empty()
        || !e.owner.generic_args.is_empty()
    {
        return None;
    }
    let links = vm.game_links.as_ref()?;
    let (owner, method) = (key.type_name.as_str(), e.name.as_str());
    let target = match (owner, method, e.signature.has_this) {
        (NETWORK, "GetAllNetworkInterfaces", false) => None,
        (NETWORK, "GetPhysicalAddress", true) => links
            .iter()
            .position(|l| args.first() == Some(&Value::Object(l.adapter.object()))),
        (PHYSICAL, "GetAddressBytes" | "ToString", true) | ("System.Object", "ToString", true) => {
            let index = links
                .iter()
                .position(|l| args.first() == Some(&Value::Object(l.address.object())));
            if index.is_none() {
                return None;
            }
            index
        }
        _ => return None,
    };
    Some((|| {
        vm.validate_intrinsic_modifiers(e)?;
        let returned = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
        let expected = match method {
            "GetAllNetworkInterfaces" => format!("{NETWORK}[]"),
            "GetPhysicalAddress" => PHYSICAL.into(),
            "GetAddressBytes" => "System.Byte[]".into(),
            _ => "System.String".into(),
        };
        if vm.type_name(&returned)? != expected {
            return Err(
                Error::InvalidProgram("invalid network information return type".into()).into(),
            );
        }
        let links = vm
            .game_links
            .as_ref()
            .expect("validated domain network view");
        if method == "GetAllNetworkInterfaces" {
            let objects = links
                .iter()
                .map(|link| Value::Object(link.adapter.object()))
                .collect::<Vec<_>>();
            let element = vm.builtin_type(NETWORK);
            return array(vm, element, objects);
        }
        let link = target
            .and_then(|i| links.get(i))
            .ok_or_else(|| Error::InvalidHandle("network interface is outside this view".into()))?;
        match method {
            "GetPhysicalAddress" => Ok(Some(Value::Object(link.address.object()))),
            "GetAddressBytes" => array(
                vm,
                TypeHandle::builtin(5),
                link.bytes
                    .iter()
                    .map(|v| Value::I32(i32::from(*v)))
                    .collect(),
            ),
            "ToString" => {
                let hex = link
                    .bytes
                    .iter()
                    .map(|v| format!("{v:02X}"))
                    .collect::<String>();
                Ok(Some(Value::Object(vm.string(&hex)?)))
            }
            _ => unreachable!(),
        }
    })())
}

fn array(vm: &mut Runtime, element: TypeHandle, values: Vec<Value>) -> VmResult<Option<Value>> {
    vm.heap.check_array_allocation_for_type(
        &element,
        values.len(),
        1,
        values.first().unwrap_or(&Value::Null),
    )?;
    Ok(Some(Value::Object(vm.heap.allocate(
        ObjectData::Array {
            element_type: element,
            lengths: vec![values.len()],
            lower_bounds: vec![0],
            elements: values.into(),
        },
    )?)))
}

