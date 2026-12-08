use super::*;

impl Runtime {
    pub(crate) fn globalization_named_culture(&mut self, name: &str) -> Result<Value> {
        let name = canonical_culture(name)?;
        self.global_new_culture(&name, false, true)
    }
    pub(crate) fn globalization_culture_name(&self, culture: &Value) -> Result<String> {
        self.global_name(culture)
    }
    pub(super) fn global_static(&self, token: u32) -> Option<Value> {
        self.statics
            .iter()
            .find(|(key, _)| {
                key.assembly == usize::MAX && key.token == token && key.owner.is_builtin()
            })
            .map(|(_, v)| v.clone())
    }
    pub(super) fn global_set_static(&mut self, owner: &str, token: u32, value: Value) {
        let ty = self.builtin_type(owner);
        self.statics.insert(field(&ty, token), value);
    }
    fn global_new_culture(&mut self, name: &str, readonly: bool, user: bool) -> Result<Value> {
        let text = Value::Object(self.string(name)?);
        self.global_instance(
            CULTURE,
            &[
                (NAME, text),
                (READ_ONLY, Value::I32(i32::from(readonly))),
                (
                    USER_OVERRIDE,
                    Value::I32(i32::from(user && !name.is_empty())),
                ),
            ],
        )
    }
    pub(crate) fn globalization_invariant_culture(&mut self) -> Result<Value> {
        if let Some(value) = self.global_static(INVARIANT) {
            return Ok(value);
        }
        let value = self.global_new_culture("", true, false)?;
        self.global_set_static(CULTURE, INVARIANT, value.clone());
        Ok(value)
    }
    fn global_cached_named(&mut self, name: &str, kind: &str, token: u32) -> Result<Value> {
        let mut entries = match self.global_static(token) {
            Some(value) => self.array_elements(&value)?,
            None => vec![],
        };
        for value in &entries {
            if self.global_name(value)? == name {
                return Ok(value.clone());
            }
        }
        let value = if kind == CULTURE {
            self.global_new_culture(name, true, false)?
        } else {
            let text = Value::Object(self.string(name)?);
            self.global_instance(kind, &[(NAME, text)])?
        };
        entries.push(value.clone());
        let ty = self.builtin_type(kind);
        let array = self.make_array(ty, entries)?;
        self.global_set_static(kind, token, Value::Object(array));
        Ok(value)
    }
    fn global_cached_culture(&mut self, name: &str) -> Result<Value> {
        self.global_cached_named(name, CULTURE, CULTURE_CACHE)
    }
    pub(super) fn global_compare_info(&mut self, name: &str) -> Result<Value> {
        let culture = self.global_cached_culture(name)?;
        self.global_culture_compare_info(&culture)
    }
    fn global_culture_compare_info(&mut self, culture: &Value) -> Result<Value> {
        let cached = self.global_get(culture, COMPARE_INFO)?;
        if !matches!(cached, Value::Null) {
            return Ok(cached);
        }
        let name = self.global_name(culture)?;
        let result = if self.global_flag(culture, USER_OVERRIDE)? {
            self.global_compare_info(&name)?
        } else {
            let text = Value::Object(self.string(&name)?);
            self.global_instance(COMPARE, &[(NAME, text)])?
        };
        self.global_put(culture, COMPARE_INFO, result.clone())?;
        Ok(result)
    }
    fn global_clone_culture(&mut self, value: &Value, readonly: bool) -> VmResult<Value> {
        let ObjectData::Instance { ty, fields } = self.heap.get(value.as_object()?)? else {
            return Err(invalid("culture clone receiver").into());
        };
        let mut fields = fields.clone();
        fields.insert(field(ty, READ_ONLY), Value::I32(i32::from(readonly)));
        let ty = ty.clone();
        let object = self.heap.allocate(ObjectData::Instance { ty, fields })?;
        let _root = self.heap.root(object)?;
        let cloned = Value::Object(object);
        self.global_clone_culture_date_format(value, &cloned, readonly)?;
        self.global_clone_culture_number_format(value, &cloned, readonly)?;
        Ok(cloned)
    }
    fn global_context_key(&mut self, ui: bool) -> Result<Value> {
        let token = if ui { UI_KEY } else { CURRENT_KEY };
        if let Some(value) = self.global_static(token) {
            return Ok(value);
        }
        let culture = self.builtin_type(CULTURE);
        let mut ty = self.builtin_type("System.Threading.AsyncLocal`1");
        ty.generic_args = (vec![culture]).into();
        let value = Value::Object(self.heap.allocate(ObjectData::Instance {
            ty,
            fields: crate::value::FieldMap::new(),
        })?);
        self.global_set_static(CULTURE, token, value.clone());
        Ok(value)
    }
    fn global_current_value(&self, ui: bool) -> Result<Value> {
        if let Some(key) = self.global_static(if ui { UI_KEY } else { CURRENT_KEY }) {
            let value = self.globalization_context_get(key.as_object()?)?;
            if !matches!(value, Value::Null) {
                return Ok(value);
            }
        }
        Ok(self
            .global_static(if ui { DEFAULT_UI } else { DEFAULT_CURRENT })
            .unwrap_or(Value::Null))
    }
    pub(crate) fn globalization_current_name(&self, ui: bool) -> Result<String> {
        let value = self.global_current_value(ui)?;
        if matches!(value, Value::Null) {
            Ok(String::new())
        } else {
            self.global_name(&value)
        }
    }
    pub(crate) fn globalization_is_invariant_culture(&self, value: &Value) -> Result<bool> {
        if matches!(value, Value::Null) {
            return Ok(self.globalization_current_name(false)?.is_empty());
        }
        let ObjectData::Instance { ty, .. } = self.heap.get(value.as_object()?)? else {
            return Ok(false);
        };
        Ok(ty.is_builtin()
            && self.base_type_name(ty)? == CULTURE
            && self.global_name(value)?.is_empty())
    }
    fn global_current_culture(&mut self, ui: bool) -> Result<Value> {
        let value = self.global_current_value(ui)?;
        if matches!(value, Value::Null) {
            self.globalization_invariant_culture()
        } else {
            Ok(value)
        }
    }
    pub(crate) fn globalization_get_current_culture(&mut self, ui: bool) -> Result<Value> {
        self.global_current_culture(ui)
    }
    pub(crate) fn globalization_set_current_culture(
        &mut self,
        ui: bool,
        value: Value,
    ) -> VmResult<()> {
        self.global_culture_argument(&value)?;
        let key = self.global_context_key(ui)?;
        self.globalization_context_set(key.as_object()?, value)
    }
    pub(crate) fn global_culture_argument(&mut self, value: &Value) -> Result<String> {
        if matches!(value, Value::Null) {
            return Err(null("culture"));
        }
        if !self.global_type(value, CULTURE)? {
            return Err(Error::Unsupported(
                "derived/custom CultureInfo provider".into(),
            ));
        }
        self.global_name(value)
    }
    pub(super) fn global_culture_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
        p: &[&str],
        r: &str,
    ) -> VmResult<Option<Value>> {
        if !e.owner.generic_args.is_empty()
            || !matches!(
                owner,
                CULTURE | "System.Object" | "System.ICloneable" | "System.IFormatProvider"
            )
        {
            return Err(unsupported(e));
        }
        if owner == "System.ICloneable" && e.name != "Clone"
            || owner == "System.IFormatProvider" && e.name != "GetFormat"
            || owner == "System.Object"
                && !matches!(e.name.as_str(), "Equals" | "GetHashCode" | "ToString")
        {
            return Err(unsupported(e));
        }
        if !e.signature.has_this {
            if owner != CULTURE {
                return Err(unsupported(e));
            }
            match e.name.as_str() {
                "get_InvariantCulture" if p.is_empty() && r == CULTURE => {
                    return Ok(Some(self.globalization_invariant_culture()?))
                }
                "get_CurrentCulture" | "get_CurrentUICulture" if p.is_empty() && r == CULTURE => {
                    return Ok(Some(
                        self.global_current_culture(e.name == "get_CurrentUICulture")?,
                    ))
                }
                "get_DefaultThreadCurrentCulture" | "get_DefaultThreadCurrentUICulture"
                    if p.is_empty() && r == CULTURE =>
                {
                    return Ok(Some(
                        self.global_static(if e.name == "get_DefaultThreadCurrentUICulture" {
                            DEFAULT_UI
                        } else {
                            DEFAULT_CURRENT
                        })
                        .unwrap_or(Value::Null),
                    ))
                }
                "set_CurrentCulture" | "set_CurrentUICulture"
                    if p == [CULTURE] && r == "System.Void" =>
                {
                    self.global_culture_argument(&args[0])?;
                    let key = self.global_context_key(e.name == "set_CurrentUICulture")?;
                    self.globalization_context_set(key.as_object()?, args[0].clone())?;
                    return Ok(None);
                }
                "set_DefaultThreadCurrentCulture" | "set_DefaultThreadCurrentUICulture"
                    if p == [CULTURE] && r == "System.Void" =>
                {
                    if !matches!(args[0], Value::Null) {
                        self.global_culture_argument(&args[0])?;
                    }
                    self.global_set_static(
                        CULTURE,
                        if e.name == "set_DefaultThreadCurrentUICulture" {
                            DEFAULT_UI
                        } else {
                            DEFAULT_CURRENT
                        },
                        args[0].clone(),
                    );
                    return Ok(None);
                }
                "GetCultureInfo" if p == ["System.String"] && r == CULTURE => {
                    if matches!(args[0], Value::Null) {
                        return Err(null("name").into());
                    }
                    let name = canonical_culture(&self.get_string(args[0].as_object()?)?)?;
                    return Ok(Some(self.global_cached_culture(&name)?));
                }
                "ReadOnly" if p == [CULTURE] && r == CULTURE => {
                    self.global_culture_argument(&args[0])?;
                    return Ok(Some(if self.global_flag(&args[0], READ_ONLY)? {
                        args[0].clone()
                    } else {
                        self.global_clone_culture(&args[0], true)?
                    }));
                }
                _ => return Err(unsupported(e)),
            }
        }
        if e.name == ".ctor"
            && owner == CULTURE
            && (p == ["System.String"] || p == ["System.String", "System.Boolean"])
            && r == "System.Void"
        {
            if !self.global_type(&args[0], CULTURE)? {
                return Err(unsupported(e));
            }
            if matches!(args[1], Value::Null) {
                return Err(null("name").into());
            }
            let name = canonical_culture(&self.get_string(args[1].as_object()?)?)?;
            let text = Value::Object(self.string(&name)?);
            self.global_put(&args[0], NAME, text)?;
            self.global_put(&args[0], READ_ONLY, Value::I32(0))?;
            self.global_put(
                &args[0],
                USER_OVERRIDE,
                Value::I32(if name.is_empty() {
                    0
                } else if args.len() == 3 {
                    i32::from(args[2].as_i32()? != 0)
                } else {
                    1
                }),
            )?;
            return Ok(None);
        }
        let name = self.global_culture_argument(&args[0])?;
        let value = match e.name.as_str() {
            "GetFormat" if p == ["System.Type"] && r == "System.Object" => {
                if matches!(args[1], Value::Null) {
                    Value::Null
                } else {
                    let requested = self.reflected_type(&args[1])?;
                    let date_info = self.builtin_type("System.Globalization.DateTimeFormatInfo");
                    if requested == date_info {
                        self.global_culture_date_format(&args[0])?
                    } else if requested == self.builtin_type("System.Globalization.NumberFormatInfo") {
                        self.global_culture_number_format(&args[0])?
                    } else { Value::Null }
                }
            }
            "get_DateTimeFormat" if p.is_empty() && r == "System.Globalization.DateTimeFormatInfo" => {
                self.global_culture_date_format(&args[0])?
            }
            "get_NumberFormat" if p.is_empty() && r == "System.Globalization.NumberFormatInfo" => {
                self.global_culture_number_format(&args[0])?
            }
            "set_NumberFormat" if p == ["System.Globalization.NumberFormatInfo"] && r == "System.Void" => {
                self.global_culture_set_number_format(&args[0], args[1].clone())?;
                return Ok(None);
            }
            "set_DateTimeFormat" if p == ["System.Globalization.DateTimeFormatInfo"] && r == "System.Void" => {
                self.global_culture_set_date_format(&args[0], args[1].clone())?;
                return Ok(None);
            }
            "get_Name" | "ToString" if p.is_empty() && r == "System.String" => {
                Value::Object(self.string(&name)?)
            }
            "get_Parent" if p.is_empty() && r == CULTURE => {
                let parent = match name.as_str() {
                    "zh-CN" | "zh-SG" => "zh-Hans",
                    "zh-TW" | "zh-HK" | "zh-MO" => "zh-Hant",
                    _ => name.rsplit_once('-').map(|(p, _)| p).unwrap_or(""),
                };
                let cached = self.global_get(&args[0], PARENT)?;
                if !matches!(cached, Value::Null) {
                    cached
                } else {
                    let value = if parent.is_empty() {
                        self.globalization_invariant_culture()?
                    } else {
                        self.global_new_culture(
                            parent,
                            false,
                            self.global_flag(&args[0], USER_OVERRIDE)?,
                        )?
                    };
                    self.global_put(&args[0], PARENT, value.clone())?;
                    value
                }
            }
            "get_CompareInfo" if p.is_empty() && r == COMPARE => {
                self.global_culture_compare_info(&args[0])?
            }
            "get_IsNeutralCulture" if p.is_empty() && r == "System.Boolean" => {
                Value::I32(i32::from(icu::neutral(&name)?))
            }
            "get_IsReadOnly" if p.is_empty() && r == "System.Boolean" => {
                Value::I32(i32::from(self.global_flag(&args[0], READ_ONLY)?))
            }
            "get_UseUserOverride" if p.is_empty() && r == "System.Boolean" => {
                Value::I32(i32::from(self.global_flag(&args[0], USER_OVERRIDE)?))
            }
            "get_LCID" if p.is_empty() && r == "System.Int32" => Value::I32(icu::lcid(&name)?),
            "get_TwoLetterISOLanguageName" if p.is_empty() && r == "System.String" => {
                Value::Object(self.string(&icu::language(&name)?)?)
            }
            "get_EnglishName" | "get_NativeName" | "get_DisplayName"
                if p.is_empty() && r == "System.String" =>
            {
                let language = if e.name == "get_EnglishName" {
                    "en".into()
                } else if e.name == "get_NativeName" {
                    name.clone()
                } else {
                    self.globalization_current_name(true)?
                };
                Value::Object(self.string_utf16(icu::display_name(&name, &language)?)?)
            }
            "Clone" if p.is_empty() && r == "System.Object" => {
                self.global_clone_culture(&args[0], false)?
            }
            "Equals" if p == ["System.Object"] && r == "System.Boolean" => Value::I32(i32::from(
                self.global_type(&args[1], CULTURE)? && self.global_name(&args[1])? == name,
            )),
            "GetHashCode" if p.is_empty() && r == "System.Int32" => {
                Value::I32(hash_bytes(name.bytes()))
            }
            _ => return Err(unsupported(e)),
        };
        Ok(Some(value))
    }
}
