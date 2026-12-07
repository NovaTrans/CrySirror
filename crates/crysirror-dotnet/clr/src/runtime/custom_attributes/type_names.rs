use super::*;

fn malformed(name: &str) -> Error {
    Error::TypeLoad(format!(
        "invalid or unresolved serialized attribute type '{name}'"
    ))
}

fn split_top(text: &str, separator: u8) -> Result<Vec<&str>> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if byte == b'\\' {
            escaped = true;
            continue;
        }
        match byte {
            b'[' => {
                depth += 1;
                if depth > 128 {
                    return Err(malformed(text));
                }
            }
            b']' => {
                depth = depth.checked_sub(1).ok_or_else(|| malformed(text))?;
            }
            b if b == separator && depth == 0 => {
                result.push(text[start..index].trim());
                start = index + 1;
            }
            _ => (),
        }
    }
    if depth != 0 || escaped {
        return Err(malformed(text));
    }
    result.push(text[start..].trim());
    Ok(result)
}

fn unescape(text: &str) -> Result<String> {
    let mut output = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            output.push(chars.next().ok_or_else(|| malformed(text))?);
        } else {
            output.push(c);
        }
    }
    Ok(output)
}

impl Runtime {
    pub(crate) fn ca_resolve_serialized(
        &mut self,
        assembly: usize,
        text: &str,
    ) -> Result<TypeHandle> {
        // CLR's serialized-name resolver treats its native UTF-8 input as
        // NUL terminated; the independent NUL probe fixes this boundary.
        self.ca_serialized_inner(assembly, text.split('\0').next().unwrap_or(""), 0)
    }

    fn ca_serialized_inner(
        &mut self,
        assembly: usize,
        text: &str,
        depth: usize,
    ) -> Result<TypeHandle> {
        if depth >= 128 || text.is_empty() || text.contains('\0') {
            return Err(malformed(text));
        }
        let parts = split_top(text, b',')?;
        let mut base = parts[0];
        let mut suffixes = Vec::new();
        loop {
            if base.ends_with('&') || base.ends_with('*') {
                let index = base.len() - 1;
                if base[..index].ends_with('\\') {
                    break;
                }
                suffixes.push(if base.ends_with('&') {
                    CompoundTypeKind::ByRef
                } else {
                    CompoundTypeKind::Pointer
                });
                base = &base[..index];
                continue;
            }
            if !base.ends_with(']') {
                break;
            }
            let mut open = None;
            let mut nesting = 0usize;
            let mut escaped = false;
            for (index, byte) in base.bytes().enumerate() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if byte == b'\\' {
                    escaped = true;
                    continue;
                }
                if byte == b'[' {
                    if nesting == 0 {
                        open = Some(index);
                    }
                    nesting += 1;
                }
                if byte == b']' {
                    nesting = nesting.checked_sub(1).ok_or_else(|| malformed(text))?;
                }
            }
            let open = open.ok_or_else(|| malformed(text))?;
            let contents = &base[open + 1..base.len() - 1];
            let kind = if contents.is_empty() {
                Some(CompoundTypeKind::Vector)
            } else if contents == "*" {
                Some(CompoundTypeKind::Array(1))
            } else if contents.bytes().all(|c| c == b',') {
                Some(CompoundTypeKind::Array(contents.len() + 1))
            } else {
                None
            };
            let Some(kind) = kind else {
                break;
            };
            suffixes.push(kind);
            base = &base[..open];
        }
        let mut generic_open = None;
        let mut escaped = false;
        for (index, byte) in base.bytes().enumerate() {
            if escaped {
                escaped = false;
                continue;
            }
            if byte == b'\\' {
                escaped = true;
                continue;
            }
            if byte == b'[' {
                generic_open = Some(index);
                break;
            }
        }
        let (name, generic_text) = if let Some(open) = generic_open {
            if !base.ends_with(']') {
                return Err(malformed(text));
            }
            (&base[..open], Some(&base[open + 1..base.len() - 1]))
        } else {
            (base, None)
        };
        let name = unescape(name)?;
        if name.is_empty() {
            return Err(malformed(text));
        }
        let requested_identity = if parts.len() > 1 {
            Some(self.ca_serialized_identity(assembly, &parts[1..])?)
        } else {
            None
        };
        let mut ty = if let Some(identity) = &requested_identity {
            let binding = self.resolve_assembly_identity(identity)?;
            self.type_from_assembly_binding(binding, &name, &mut HashSet::default(), 0)?
        } else if let Ok(local) = self.resolve_named_type(assembly, &name) {
            local
        } else {
            // Unqualified framework names use a real, already declared core
            // identity. There is no directory probe or highest-version guess.
            let candidates = self
                .assembly(assembly)?
                .references
                .iter()
                .filter(|r| {
                    matches!(
                        r.name.to_ascii_lowercase().as_str(),
                        "mscorlib" | "system.private.corelib" | "system.runtime" | "netstandard"
                    )
                })
                .map(|r| r.token)
                .collect::<Vec<_>>();
            let mut resolved = None;
            for reference in candidates {
                let binding = self.resolve_assembly_reference(assembly, reference)?;
                if let Ok(value) =
                    self.type_from_assembly_binding(binding, &name, &mut HashSet::default(), 0)
                {
                    resolved = Some(value);
                    break;
                }
            }
            resolved.ok_or_else(|| malformed(text))?
        };
        if ty.is_builtin() {
            if !self.intrinsic_type_known(&name) {
                return Err(malformed(text));
            }
            if let Some(identity) = requested_identity {
                let physical = self
                    .intrinsic_type_assembly_name(&name)
                    .ok_or_else(|| malformed(text))?;
                let physical_name = physical
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let core_alias = physical_name == "system.private.corelib"
                    && matches!(
                        identity.name.as_str(),
                        "mscorlib" | "system.runtime" | "netstandard" | "system.private.corelib"
                    );
                // Unity's Mono 3.5 System.Core, for example, defines HashSet<T>
                // itself. Keep the intrinsic type identity for execution, but
                // require a matching guest TypeDef before accepting its old
                // assembly-qualified name.
                if identity.name != physical_name && !core_alias
                    && !(self.game_host && self.assembly_identities.get(&identity)
                        .is_some_and(|&assembly| self.find_type(assembly, &name).is_ok()))
                {
                    return Err(Error::Unsupported(format!(
                        "serialized intrinsic type {name} forwarding from {} to {physical}",
                        identity.name
                    )));
                }
            }
        }
        if let Some(generic) = generic_text {
            let arguments = split_top(generic, b',')?;
            if arguments.is_empty() {
                return Err(malformed(text));
            }
            for argument in arguments {
                let argument = if argument.starts_with('[') && argument.ends_with(']') {
                    &argument[1..argument.len() - 1]
                } else {
                    argument
                };
                ty.generic_args
                    .push(self.ca_serialized_inner(assembly, argument, depth + 1)?);
            }
            self.validate_constructed_type(&ty)?;
        }
        for suffix in suffixes.into_iter().rev() {
            ty = self.compound_type(ty, suffix)?;
        }
        Ok(ty)
    }

    fn ca_serialized_identity(&self, assembly: usize, parts: &[&str]) -> Result<AssemblyIdentity> {
        let name = parts
            .first()
            .filter(|n| !n.is_empty())
            .ok_or_else(|| malformed("assembly name"))?
            .to_ascii_lowercase();
        if name.contains(['\\', '/', '\0']) {
            return Err(malformed(&name));
        }
        let mut version = None;
        let mut culture = None;
        let mut token = None;
        let mut content = None;
        for part in &parts[1..] {
            let (key, value) = part.split_once('=').ok_or_else(|| malformed(part))?;
            match key.trim().to_ascii_lowercase().as_str() {
                "version" => {
                    let numbers = value
                        .trim()
                        .split('.')
                        .map(str::parse::<u16>)
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .map_err(|_| malformed(part))?;
                    if numbers.len() != 4 || version.is_some() {
                        return Err(malformed(part));
                    }
                    version = Some([numbers[0], numbers[1], numbers[2], numbers[3]]);
                }
                "culture" => {
                    if culture.is_some() {
                        return Err(malformed(part));
                    }
                    let text = value.trim().to_ascii_lowercase();
                    culture = Some(if text == "neutral" {
                        String::new()
                    } else {
                        text
                    });
                }
                "publickeytoken" => {
                    if token.is_some() {
                        return Err(malformed(part));
                    }
                    let value = value.trim();
                    token = Some(if value.eq_ignore_ascii_case("null") {
                        None
                    } else {
                        if value.len() != 16 || !value.is_ascii() {
                            return Err(malformed(part));
                        }
                        let mut bytes = [0u8; 8];
                        for (index, byte) in bytes.iter_mut().enumerate() {
                            *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
                                .map_err(|_| malformed(part))?;
                        }
                        Some(bytes)
                    });
                }
                "contenttype" if value.trim().eq_ignore_ascii_case("WindowsRuntime") => {
                    content = Some(0x200);
                }
                _ => return Err(malformed(part)),
            }
        }
        if let (Some(version), Some(token)) = (version, token) {
            return Ok(AssemblyIdentity {
                name,
                version,
                culture: culture.unwrap_or_default(),
                public_key_token: token,
                content_type: content.unwrap_or(0),
            });
        }
        let matches = |id: &AssemblyIdentity| {
            id.name == name
                && version.is_none_or(|v| id.version == v)
                && culture.as_ref().is_none_or(|v| &id.culture == v)
                && token.is_none_or(|v| id.public_key_token == v)
                && content.is_none_or(|v| id.content_type == v)
        };
        // A player can reference another mscorlib version while running with
        // its selected core library. Resolve partial names in that context.
        // Explicit version, token and culture must still match.
        if let Some(core) = self.corlib_il {
            let identity = self.assembly(core)?.identity()?;
            if matches(&identity) {
                return Ok(identity);
            }
        }
        let mut candidates = self
            .assembly(assembly)?
            .references
            .iter()
            .map(|r| r.identity())
            .collect::<Result<Vec<_>>>()?;
        candidates.extend(
            self.assemblies
                .iter()
                .filter(|a| a.has_assembly_manifest)
                .map(|a| a.identity())
                .collect::<Result<Vec<_>>>()?,
        );
        candidates.retain(matches);
        candidates.sort_by_key(ToString::to_string);
        candidates.dedup();
        match candidates.as_slice() {
            [identity] => Ok(identity.clone()),
            _ => Err(malformed(&parts.join(","))),
        }
    }

    pub(super) fn ca_shape(&mut self, ty: &TypeHandle) -> Result<AttributeType> {
        if self.is_vector_type(ty) {
            let element = self.compound_elements.get(ty).unwrap().0.clone();
            return Ok(AttributeType::Array(Box::new(self.ca_shape(&element)?)));
        }
        if let Some(storage) = self.enum_storage_type(ty)? {
            let mut name = self.type_name(ty)?;
            if !ty.is_builtin() {
                name.push_str(", ");
                name.push_str(&self.assembly(ty.assembly)?.identity()?.to_string());
            }
            return Ok(AttributeType::Enum {
                name,
                underlying: Box::new(self.ca_shape(&storage)?),
            });
        }
        if ty.is_builtin() {
            let ty = match ty.token {
                2 => AttributeType::Boolean,
                3 => AttributeType::Char,
                4 => AttributeType::I1,
                5 => AttributeType::U1,
                6 => AttributeType::I2,
                7 => AttributeType::U2,
                8 => AttributeType::I4,
                9 => AttributeType::U4,
                10 => AttributeType::I8,
                11 => AttributeType::U8,
                12 => AttributeType::R4,
                13 => AttributeType::R8,
                14 => AttributeType::String,
                28 => AttributeType::Object,
                _ if self.base_type_name(ty)? == "System.Type" => AttributeType::Type,
                _ => return Err(format_error("invalid attribute constructor parameter type")),
            };
            return Ok(ty);
        }
        Err(format_error("invalid attribute constructor parameter type"))
    }

    pub(super) fn ca_value_type(
        &mut self,
        assembly: usize,
        shape: &AttributeType,
    ) -> Result<TypeHandle> {
        Ok(match shape {
            AttributeType::Boolean => TypeHandle::builtin(2),
            AttributeType::Char => TypeHandle::builtin(3),
            AttributeType::I1 => TypeHandle::builtin(4),
            AttributeType::U1 => TypeHandle::builtin(5),
            AttributeType::I2 => TypeHandle::builtin(6),
            AttributeType::U2 => TypeHandle::builtin(7),
            AttributeType::I4 => TypeHandle::builtin(8),
            AttributeType::U4 => TypeHandle::builtin(9),
            AttributeType::I8 => TypeHandle::builtin(10),
            AttributeType::U8 => TypeHandle::builtin(11),
            AttributeType::R4 => TypeHandle::builtin(12),
            AttributeType::R8 => TypeHandle::builtin(13),
            AttributeType::String => TypeHandle::builtin(14),
            AttributeType::Object => TypeHandle::builtin(28),
            AttributeType::Type => self.builtin_type("System.Type"),
            AttributeType::Enum { name, .. } => self.ca_resolve_serialized(assembly, name)?,
            AttributeType::Array(element) => {
                let element = self.ca_value_type(assembly, element)?;
                self.compound_type(element, CompoundTypeKind::Vector)?
            }
        })
    }
}
