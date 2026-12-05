//! Direct, bounded system-ICU provider. No CLR, subprocess, or managed assembly
//! participates in guest execution. All option collators are immutable once
//! cached and used while holding the cache mutex; the native handles have RAII.
use super::*;
use crate::runtime::native_library::{self, NativeLibrary};
use std::ffi::{c_char, c_void, CString};
use std::sync::{Mutex, OnceLock};

type NativeResult<T> = std::result::Result<T, String>;
type Open = unsafe extern "C" fn(*const c_char, *mut i32) -> *mut c_void;
type Close = unsafe extern "C" fn(*mut c_void);
type Compare = unsafe extern "C" fn(*const c_void, *const u16, i32, *const u16, i32) -> i32;
type SortKey = unsafe extern "C" fn(*const c_void, *const u16, i32, *mut u8, i32) -> i32;
type GetStrength = unsafe extern "C" fn(*const c_void) -> i32;
type SetAttribute = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32);
type SetMaxVariable = unsafe extern "C" fn(*mut c_void, i32, *mut i32);
type GetRules = unsafe extern "C" fn(*const c_void, *mut i32) -> *const u16;
type OpenRules =
    unsafe extern "C" fn(*const u16, i32, i32, i32, *mut c_void, *mut i32) -> *mut c_void;
type Version = unsafe extern "C" fn(*mut u8);
type CollationVersion = unsafe extern "C" fn(*const c_void, *mut u8);
type Character = unsafe extern "C" fn(i32) -> i32;
type OpenElements = unsafe extern "C" fn(*const c_void, *const u16, i32, *mut i32) -> *mut c_void;
type StepElement = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
type Locale = unsafe extern "C" fn(*const c_char, *mut c_char, i32, *mut i32) -> i32;
type Lcid = unsafe extern "C" fn(*const c_char) -> u32;
type Display = unsafe extern "C" fn(*const c_char, *const c_char, *mut u16, i32, *mut i32) -> i32;

pub(super) mod search;
pub(super) mod dates;
mod date_locale_data;
pub(super) mod numbers;

struct Api {
    version: [u8;4],
    // Each stored function pointer is borrowed from these process-lived handles.
    _libraries: Vec<NativeLibrary>,
    open: Open,
    close: Close,
    compare: Compare,
    sort_key: SortKey,
    strength: GetStrength,
    attribute: SetAttribute,
    max_variable: SetMaxVariable,
    rules: GetRules,
    open_rules: OpenRules,
    collation_version: CollationVersion,
    upper: Character,
    lower: Character,
    open_elements: OpenElements,
    close_elements: Close,
    next_element: StepElement,
    previous_element: StepElement,
    search: search::SearchApi,
    dates: dates::DateApi,
    numbers: numbers::NumberApi,
    canonical: Locale,
    language: Locale,
    country: Locale,
    lcid: Lcid,
    display: Display,
    description: String,
}

static API: OnceLock<NativeResult<Api>> = OnceLock::new();
static COLLATIONS: OnceLock<Mutex<HashMap<(String, i32), Collator>>> = OnceLock::new();

unsafe fn symbol<T: Copy>(library: &NativeLibrary, name: &str, suffix: &str) -> NativeResult<T> { unsafe {
    let name = CString::new(format!("{name}{suffix}")).map_err(|_| "ICU symbol name".to_owned())?;
    let pointer = library.symbol(&name)?;
    if std::mem::size_of::<T>() != std::mem::size_of_val(&pointer) {
        return Err(format!(
            "ICU function pointer representation for {}",
            name.to_string_lossy()
        ));
    }
    Ok(std::mem::transmute_copy(&pointer))
}}

struct Candidate {
    common: String,
    collation: String,
    major: Option<u8>,
}

fn library_override(
    common: Option<std::ffi::OsString>,
    collation: Option<std::ffi::OsString>,
) -> NativeResult<Option<Candidate>> {
    let (common, collation) = match (common, collation) {
        (None, None) => return Ok(None),
        (Some(common), Some(collation)) => (common, collation),
        _ => {
            return Err(
                "UNITY_CLR_ICU_COMMON and UNITY_CLR_ICU_COLLATION must both be specified".into(),
            )
        }
    };
    let common = common
        .into_string()
        .map_err(|_| "UNITY_CLR_ICU_COMMON must be Unicode")?;
    let collation = collation
        .into_string()
        .map_err(|_| "UNITY_CLR_ICU_COLLATION must be Unicode")?;
    native_library::validate_module_name(&common)?;
    native_library::validate_module_name(&collation)?;
    Ok(Some(Candidate {
        common,
        collation,
        major: None,
    }))
}

fn candidates(windows: bool, apple: bool) -> Vec<Candidate> {
    let mut result = Vec::new();
    // Preserve the existing Linux version preference. A new installation with
    // an unlisted major can still be discovered through its normal base names.
    for version in (54..=100).rev() {
        let (common, collation) = if windows {
            (format!("icuuc{version}.dll"), format!("icuin{version}.dll"))
        } else if apple {
            (
                format!("libicuuc.{version}.dylib"),
                format!("libicui18n.{version}.dylib"),
            )
        } else {
            (
                format!("libicuuc.so.{version}"),
                format!("libicui18n.so.{version}"),
            )
        };
        result.push(Candidate {
            common,
            collation,
            major: Some(version),
        });
    }
    let names: &[(&str, &str)] = if windows {
        &[("icuuc.dll", "icuin.dll"), ("icu.dll", "icu.dll")]
    } else if apple {
        &[
            ("libicuuc.dylib", "libicui18n.dylib"),
            ("/usr/lib/libicucore.A.dylib", "/usr/lib/libicucore.A.dylib"),
        ]
    } else {
        &[("libicuuc.so", "libicui18n.so")]
    };
    result.extend(names.iter().map(|(common, collation)| Candidate {
        common: (*common).into(),
        collation: (*collation).into(),
        major: None,
    }));
    result
}

unsafe fn load_candidate(candidate: Candidate) -> NativeResult<Api> { unsafe {
    // Validate the entire pair before either library's initializers can run.
    native_library::validate_module_name(&candidate.common)?;
    native_library::validate_module_name(&candidate.collation)?;
    let common = NativeLibrary::open(&candidate.common)?;
    let collation = NativeLibrary::open(&candidate.collation)?;
    let suffixes = match candidate.major {
        Some(major) => vec![format!("_{major}")],
        None => std::iter::once(String::new())
            .chain((54..=255).rev().map(|major| format!("_{major}")))
            .collect(),
    };
    let (suffix, native) = suffixes
        .into_iter()
        .find_map(|suffix| {
            let get_version: Version = unsafe { symbol(&common, "u_getVersion", &suffix).ok()? };
            let mut native = [0u8; 4];
            unsafe {
                get_version(native.as_mut_ptr());
            }
            let accepted =
                native[0] >= 54 && candidate.major.is_none_or(|major| major == native[0]);
            accepted.then_some((suffix, native))
        })
        .ok_or_else(|| "ICU >=54 version entry point is unavailable or mismatched".to_owned())?;
    let get_unicode: Version = symbol(&common, "u_getUnicodeVersion", &suffix)?;
    let mut unicode = [0u8; 4];
    get_unicode(unicode.as_mut_ptr());
    // All required functions must exist together. A partial Windows system ICU
    // or Apple provider is refused instead of falling back to ordinal behavior.
    Ok(Api {
        version: native,
        open: symbol(&collation, "ucol_open", &suffix)?,
        close: symbol(&collation, "ucol_close", &suffix)?,
        compare: symbol(&collation, "ucol_strcoll", &suffix)?,
        sort_key: symbol(&collation, "ucol_getSortKey", &suffix)?,
        strength: symbol(&collation, "ucol_getStrength", &suffix)?,
        attribute: symbol(&collation, "ucol_setAttribute", &suffix)?,
        max_variable: symbol(&collation, "ucol_setMaxVariable", &suffix)?,
        rules: symbol(&collation, "ucol_getRules", &suffix)?,
        open_rules: symbol(&collation, "ucol_openRules", &suffix)?,
        collation_version: symbol(&collation, "ucol_getVersion", &suffix)?,
        upper: symbol(&common, "u_toupper", &suffix)?,
        lower: symbol(&common, "u_tolower", &suffix)?,
        open_elements: symbol(&collation, "ucol_openElements", &suffix)?,
        close_elements: symbol(&collation, "ucol_closeElements", &suffix)?,
        next_element: symbol(&collation, "ucol_next", &suffix)?,
        previous_element: symbol(&collation, "ucol_previous", &suffix)?,
        search: search::load(&collation, &suffix)?,
        dates: dates::load(&collation, &suffix)?,
        numbers: numbers::load(&collation, &suffix)?,
        canonical: symbol(&common, "uloc_canonicalize", &suffix)?,
        language: symbol(&common, "uloc_getLanguage", &suffix)?,
        country: symbol(&common, "uloc_getCountry", &suffix)?,
        lcid: symbol(&common, "uloc_getLCID", &suffix)?,
        display: symbol(&common, "uloc_getDisplayName", &suffix)?,
        description: format!("system-icu {}.{}.{}.{}; Unicode {}.{}.{}.{}; CoreCLR8 option tailoring; default culture invariant; libraries {} + {}; symbol suffix {}",
            native[0], native[1], native[2], native[3], unicode[0], unicode[1], unicode[2], unicode[3],
            candidate.common, candidate.collation, if suffix.is_empty() { "none" } else { &suffix }),
        _libraries: vec![common, collation],
    })
}}

fn load() -> NativeResult<Api> {
    if !native_library::AVAILABLE {
        return Err(
            "this target has no dynamic ICU loader; a host globalization backend is required"
                .into(),
        );
    }
    if let Some(candidate) = library_override(
        std::env::var_os("UNITY_CLR_ICU_COMMON"),
        std::env::var_os("UNITY_CLR_ICU_COLLATION"),
    )? {
        // An explicit application provider is a contract, not a search hint.
        // Never silently substitute a different system version on failure.
        return unsafe { load_candidate(candidate) }
            .map_err(|message| format!("configured ICU libraries are unavailable: {message}"));
    }
    let mut last_error = None;
    for candidate in candidates(cfg!(windows), cfg!(target_vendor = "apple")) {
        match unsafe { load_candidate(candidate) } {
            Ok(api) => return Ok(api),
            Err(message) => last_error = Some(message),
        }
    }
    Err(format!(
        "system ICU >=54 with the required C interface is unavailable: {}",
        last_error.unwrap_or_else(|| "no loader candidates".into())
    ))
}

fn api() -> Result<&'static Api> {
    API.get_or_init(load)
        .as_ref()
        .map_err(|message| Error::Unsupported(message.clone()))
}

pub(super) fn description() -> String {
    match api() {
        Ok(api) => format!(
            "{}; invariant collation {}",
            api.description,
            sort_version("")
                .map(|v| v.to_string())
                .unwrap_or_else(|error| format!("unavailable: {error}"))
        ),
        Err(error) => format!("unavailable: {error}"),
    }
}

fn status(code: i32, operation: &str) -> Result<()> {
    if code > 0 {
        Err(Error::Host(format!(
            "ICU {operation} failed with UErrorCode {code}"
        )))
    } else {
        Ok(())
    }
}

fn native_name(name: &str) -> Result<CString> {
    CString::new(name).map_err(|_| {
        managed(
            "System.Globalization.CultureNotFoundException",
            "culture name contains a null character",
        )
    })
}

fn locale_part(function: Locale, name: &str) -> Result<String> {
    let name = native_name(name)?;
    let mut buffer = vec![0u8; 512];
    let mut error = 0;
    let length = unsafe {
        function(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len() as i32,
            &mut error,
        )
    };
    status(error, "locale metadata")?;
    if length < 0 || length as usize >= buffer.len() {
        return Err(argument("culture name is too long"));
    }
    String::from_utf8(buffer[..length as usize].to_vec())
        .map_err(|_| invalid("ICU locale metadata is not UTF-8"))
}

pub(super) fn canonical(name: &str) -> Result<String> {
    if name.is_empty() {
        return Ok(String::new());
    }
    let folded = name.to_ascii_lowercase();
    if name.contains('_') || folded == "zh-chs" || folded == "zh-cht" {
        return Err(Error::Unsupported(
            "alternate-sort names and legacy culture aliases".into(),
        ));
    }
    if name.len() > 85
        || !name.is_ascii()
        || name
            .bytes()
            .any(|c| !c.is_ascii_alphanumeric() && c != b'-')
    {
        return Err(managed(
            "System.Globalization.CultureNotFoundException",
            "invalid or unsupported culture name",
        ));
    }
    if folded.contains("-u-") || folded.contains("-t-") || folded.contains("-x-") {
        return Err(Error::Unsupported(
            "extended culture keywords and alternate sort names".into(),
        ));
    }
    let api = api()?;
    let language = locale_part(api.language, name)?;
    if language.is_empty() || language.len() > 8 {
        return Err(managed(
            "System.Globalization.CultureNotFoundException",
            "invalid language name",
        ));
    }
    Ok(locale_part(api.canonical, name)?.replace('_', "-"))
}

pub(super) fn language(name: &str) -> Result<String> {
    if name.is_empty() {
        return Ok("iv".into());
    }
    locale_part(api()?.language, name)
}

pub(super) fn neutral(name: &str) -> Result<bool> {
    Ok(!name.is_empty() && locale_part(api()?.country, name)?.is_empty())
}

pub(super) fn lcid(name: &str) -> Result<i32> {
    if name.is_empty() {
        return Ok(127);
    }
    let api = api()?;
    let name = native_name(&locale_part(api.canonical, name)?)?;
    let value = unsafe { (api.lcid)(name.as_ptr()) };
    Ok(if value == 0 { 4096 } else { value as i32 })
}

pub(super) fn display_name(name: &str, language: &str) -> Result<Vec<u16>> {
    if name.is_empty() {
        return Ok("Invariant Language (Invariant Country)"
            .encode_utf16()
            .collect());
    }
    let name = native_name(name)?;
    let language = native_name(language)?;
    let mut result = vec![0u16; 512];
    let mut error = 0;
    let size = unsafe {
        (api()?.display)(
            name.as_ptr(),
            language.as_ptr(),
            result.as_mut_ptr(),
            result.len() as i32,
            &mut error,
        )
    };
    status(error, "locale display name")?;
    if size < 0 || size as usize > result.len() {
        return Err(invalid("ICU display-name length"));
    }
    result.truncate(size as usize);
    Ok(result)
}

struct Collator {
    handle: usize,
    api: &'static Api,
}
impl Drop for Collator {
    fn drop(&mut self) {
        unsafe { (self.api.close)(self.handle as *mut c_void) }
    }
}

fn collator(name: &str, options: i32) -> Result<Collator> {
    let api = api()?;
    let name = native_name(name)?;
    let mut error = 0;
    let pointer = unsafe { (api.open)(name.as_ptr(), &mut error) };
    if error > 0 {
        if !pointer.is_null() {
            unsafe {
                (api.close)(pointer);
            }
        }
        status(error, "open collator")?;
    }
    if pointer.is_null() {
        return Err(managed("System.OutOfMemoryException", "ICU collator"));
    }
    let mut result = Collator {
        handle: pointer as usize,
        api,
    };
    let ignore_case = options & 1 != 0;
    let ignore_nonspace = options & 2 != 0;
    let ignore_symbols = options & 4 != 0;
    let ignore_kana = options & 8 != 0;
    let ignore_width = options & 16 != 0;
    let mut strength = unsafe { (api.strength)(pointer) };
    if ignore_case {
        strength = 1;
    }
    if ignore_nonspace {
        strength = 0;
    }
    let kana_rules = ignore_kana != (strength < 2);
    let width_rules = ignore_width != (strength < 2);
    if kana_rules || width_rules {
        let mut length = 0;
        let original = unsafe { (api.rules)(pointer, &mut length) };
        if length < 0 {
            return Err(invalid("ICU rules length"));
        }
        let mut rules = if length == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(original, length as usize) }.to_vec()
        };
        if kana_rules {
            if ignore_kana {
                for ch in 0x3041..=0x309e {
                    if ch <= 0x3096 || ch >= 0x309d {
                        rules.extend([38, ch, 61, ch + 0x60]);
                    }
                }
            } else {
                for &ch in super::rules_data::HIRAGANA {
                    rules.extend([38, ch, 60, ch + 0x60]);
                }
            }
        }
        if width_rules {
            for (&low, &high) in super::rules_data::WIDTH_LOWER
                .iter()
                .zip(super::rules_data::WIDTH_HIGHER)
            {
                let escape = matches!(low, 0x21..=0x2f | 0x3a..=0x40 | 0x5b..=0x60 | 0x7b..=0x7e);
                if ignore_symbols
                    && !ignore_width
                    && (escape || matches!(high,0xffe0..=0xffe6 | 0xff61..=0xff65))
                {
                    continue;
                }
                rules.push(38);
                if escape {
                    rules.push(92);
                }
                rules.extend([low, if ignore_width { 61 } else { 60 }, high]);
            }
            if ignore_case && !ignore_width {
                for ch in 0xff21..=0xff3a {
                    rules.extend([38, ch + 0x20, 61, ch]);
                }
            }
        }
        rules.extend([38, 97, 61, 97]);
        error = 0;
        let replacement = unsafe {
            (api.open_rules)(
                rules.as_ptr(),
                rules.len() as i32,
                -1,
                strength,
                std::ptr::null_mut(),
                &mut error,
            )
        };
        if error > 0 {
            if !replacement.is_null() {
                unsafe {
                    (api.close)(replacement);
                }
            }
            status(error, "collation option tailoring")?;
        }
        if replacement.is_null() {
            return Err(managed(
                "System.OutOfMemoryException",
                "ICU option collator",
            ));
        }
        result = Collator {
            handle: replacement as usize,
            api,
        };
    }
    let pointer = result.handle as *mut c_void;
    error = 0;
    unsafe {
        if ignore_symbols {
            (api.attribute)(pointer, 1, 20, &mut error); // ALTERNATE_HANDLING = SHIFTED
            (api.max_variable)(pointer, 0x1003, &mut error); // REORDER_CODE_CURRENCY
        }
        (api.attribute)(pointer, 5, strength, &mut error); // STRENGTH
        if strength < 2 && !ignore_case {
            (api.attribute)(pointer, 3, 17, &mut error);
        } // CASE_LEVEL = ON
    }
    status(error, "collation attributes")?;
    Ok(result)
}

fn with_collator<T>(
    name: &str,
    options: i32,
    operation: impl FnOnce(&Collator) -> Result<T>,
) -> Result<T> {
    let key = (name.to_owned(), options & 31);
    let mut cache = COLLATIONS
        .get_or_init(|| Mutex::new(HashMap::default()))
        .lock()
        .map_err(|_| Error::Host("ICU cache lock poisoned".into()))?;
    if !cache.contains_key(&key) {
        let value = collator(name, options)?;
        if cache.len() >= 64 {
            if let Some(old) = cache.keys().next().cloned() {
                cache.remove(&old);
            }
        }
        cache.insert(key.clone(), value);
    }
    operation(cache.get(&key).unwrap())
}

fn length(value: &[u16]) -> Result<i32> {
    i32::try_from(value.len())
        .map_err(|_| managed("System.OutOfMemoryException", "ICU string length"))
}

pub(super) fn compare(name: &str, options: i32, left: &[u16], right: &[u16]) -> Result<i32> {
    let a = length(left)?;
    let b = length(right)?;
    with_collator(name, options, |c| {
        Ok(unsafe {
            (c.api.compare)(
                c.handle as *const c_void,
                left.as_ptr(),
                a,
                right.as_ptr(),
                b,
            )
        })
    })
}

/// The selected String affix overloads use secondary or tertiary collation.
/// Compare collation elements at the requested edge, retaining the distinction
/// between ignored elements and a following combining weight. A substring
/// comparison at the pattern's UTF-16 length would miss contractions and
/// expansions and would incorrectly match some combining sequences.
pub(super) fn affix(
    name: &str,
    ignore_case: bool,
    text: &[u16],
    pattern: &[u16],
    suffix: bool,
) -> Result<bool> {
    let text_length = length(text)?;
    let pattern_length = length(pattern)?;
    with_collator(name, i32::from(ignore_case), |collator| {
        struct Elements<'a> {
            pointer: *mut c_void,
            api: &'a Api,
        }
        impl Drop for Elements<'_> {
            fn drop(&mut self) {
                unsafe { (self.api.close_elements)(self.pointer) }
            }
        }
        let open = |units: &[u16], length: i32| -> Result<Elements<'_>> {
            let mut error = 0;
            let pointer = unsafe {
                (collator.api.open_elements)(
                    collator.handle as *const c_void,
                    units.as_ptr(),
                    length,
                    &mut error,
                )
            };
            if error > 0 || pointer.is_null() {
                if !pointer.is_null() {
                    unsafe { (collator.api.close_elements)(pointer) }
                }
                status(error, "collation element iterator")?;
                return Err(managed(
                    "System.OutOfMemoryException",
                    "collation element iterator",
                ));
            }
            Ok(Elements {
                pointer,
                api: collator.api,
            })
        };
        let source = open(text, text_length)?;
        let target = open(pattern, pattern_length)?;
        let strength = unsafe { (collator.api.strength)(collator.handle as *const c_void) };
        let mask = if strength == 0 {
            0xffff0000u32
        } else if strength == 1 {
            0xffffff00
        } else {
            u32::MAX
        };
        let step = if suffix {
            collator.api.previous_element
        } else {
            collator.api.next_element
        };
        let (mut read_source, mut read_target) = (true, true);
        let (mut source_weight, mut target_weight) = (0, 0);
        loop {
            let mut error = 0;
            if read_source {
                source_weight = unsafe { step(source.pointer, &mut error) }
            }
            if read_target {
                target_weight = unsafe { step(target.pointer, &mut error) }
            }
            status(error, "collation element iteration")?;
            read_source = true;
            read_target = true;
            if target_weight == -1 {
                return Ok(source_weight == -1
                    || source_weight == 0
                    || suffix
                    || source_weight as u32 & 0xffff0000 != 0
                    || source_weight & 0xff00 == 0);
            }
            if target_weight == 0 {
                read_source = false;
                continue;
            }
            if source_weight == 0 {
                read_target = false;
                continue;
            }
            if source_weight as u32 & mask != target_weight as u32 & mask {
                return Ok(false);
            }
        }
    })
}

pub(super) fn sort_key(name: &str, options: i32, text: &[u16]) -> Result<Vec<u8>> {
    let length = length(text)?;
    with_collator(name, options, |c| {
        let needed = unsafe {
            (c.api.sort_key)(
                c.handle as *const c_void,
                text.as_ptr(),
                length,
                std::ptr::null_mut(),
                0,
            )
        };
        if needed <= 0 {
            return Err(invalid("ICU sort key size"));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(needed as usize)
            .map_err(|_| managed("System.OutOfMemoryException", "sort key"))?;
        bytes.resize(needed as usize, 0);
        let written = unsafe {
            (c.api.sort_key)(
                c.handle as *const c_void,
                text.as_ptr(),
                length,
                bytes.as_mut_ptr(),
                needed,
            )
        };
        if written != needed {
            return Err(invalid("ICU sort key changed size"));
        }
        Ok(bytes)
    })
}

pub(super) fn sort_version(name: &str) -> Result<i32> {
    with_collator(name, 0, |c| {
        let mut version = [0u8; 4];
        unsafe { (c.api.collation_version)(c.handle as *const c_void, version.as_mut_ptr()) };
        Ok(i32::from_ne_bytes(version))
    })
}

pub(super) fn change_case(
    text: &[u16],
    upper: bool,
    name: &str,
    ordinal: bool,
) -> Result<Vec<u16>> {
    let api = api()?;
    let turkish = !ordinal
        && (name == "tr" || name.starts_with("tr-") || name == "az" || name.starts_with("az-"));
    let mut result = Vec::with_capacity(text.len());
    for point in char::decode_utf16(text.iter().copied()) {
        let point = match point {
            Ok(ch) => ch as u32,
            Err(error) => {
                result.push(error.unpaired_surrogate());
                continue;
            }
        };
        let transformed = if upper {
            if ordinal && point > 0xffff {
                super::unicode15::upper(point)
            } else if ordinal && matches!(point, 0x131 | 0x17f) || name.is_empty() && point == 0x131
            {
                point
            } else if turkish && point == 0x69 {
                0x130
            } else {
                (unsafe { (api.upper)(point as i32) }) as u32
            }
        } else if name.is_empty() && point == 0x130 {
            point
        } else if turkish && point == 0x49 {
            0x131
        } else {
            (unsafe { (api.lower)(point as i32) }) as u32
        };
        let ch = char::from_u32(transformed)
            .ok_or_else(|| invalid("ICU returned an invalid Unicode scalar"))?;
        result.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
    }
    Ok(result)
}

// CoreCLR's ICU ordinal path orders a valid supplementary scalar after every
// single UTF-16 code unit (including an unpaired surrogate), rather than
// comparing the transformed UTF-16 arrays lexicographically.
pub(super) fn compare_ordinal_ignore_case(left: &[u16], right: &[u16]) -> Result<i32> {
    let left = change_case(left, true, "", true)?;
    let right = change_case(right, true, "", true)?;
    let scalar = |v: std::result::Result<char, std::char::DecodeUtf16Error>| match v {
        Ok(c) => c as u32,
        Err(e) => u32::from(e.unpaired_surrogate()),
    };
    Ok(char::decode_utf16(left)
        .map(scalar)
        .cmp(char::decode_utf16(right).map(scalar)) as i32)
}

// String.CompareOrdinal and its ignore-case sibling expose the first unequal
// value's difference, while the comparison helpers above only promise a sign.
// A valid surrogate pair sorts after a single UTF-16 unit, as CoreCLR's ICU
// ordinal casing path does. Preserve the original code-unit length difference.
pub(super) fn compare_ordinal_ignore_case_difference(left: &[u16], right: &[u16]) -> Result<i32> {
    let length = i32::try_from(left.len() as i64 - right.len() as i64)
        .map_err(|_| Error::ResourceLimit("ordinal comparison length difference overflow".into()))?;
    let left = change_case(left, true, "", true)?;
    let right = change_case(right, true, "", true)?;
    let scalar = |v: std::result::Result<char, std::char::DecodeUtf16Error>| match v {
        Ok(c) => c as u32,
        Err(e) => u32::from(e.unpaired_surrogate()),
    };
    for (a, b) in char::decode_utf16(left).map(scalar).zip(char::decode_utf16(right).map(scalar)) {
        if a != b {
            return Ok(if (a > 0xffff) != (b > 0xffff) {
                if a > 0xffff { 1 } else { -1 }
            } else {
                a as i32 - b as i32
            });
        }
    }
    Ok(length)
}

#[cfg(test)]
mod portable_loader_tests {
    use super::*;

    #[test]
    fn explicit_icu_pair_is_complete_and_validated_without_loading() {
        assert!(library_override(None, None).unwrap().is_none());
        assert!(library_override(Some("common".into()), None).is_err());
        assert!(library_override(None, Some("collation".into())).is_err());
        for bad in ["", "different\0library"] {
            assert!(library_override(Some(bad.into()), Some("collation".into())).is_err());
            assert!(library_override(Some("common".into()), Some(bad.into())).is_err());
        }
        let configured = library_override(
            Some("/bundle/文化/common".into()),
            Some("/bundle/文化/collation".into()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(configured.common, "/bundle/文化/common");
        assert_eq!(configured.collation, "/bundle/文化/collation");
        assert_eq!(configured.major, None);
    }

    #[test]
    fn icu_candidates_match_os_names_and_keep_version_priority() {
        let unix = candidates(false, false);
        assert_eq!(unix[0].common, "libicuuc.so.100");
        assert_eq!(unix[46].collation, "libicui18n.so.54");
        assert_eq!(unix.last().unwrap().major, None);
        let windows = candidates(true, false);
        assert_eq!(windows[0].common, "icuuc100.dll");
        assert_eq!(windows[0].collation, "icuin100.dll");
        assert!(windows
            .iter()
            .any(|candidate| candidate.common == "icu.dll"));
        let apple = candidates(false, true);
        assert_eq!(apple[0].common, "libicuuc.100.dylib");
        assert!(apple
            .iter()
            .any(|candidate| candidate.common == "/usr/lib/libicucore.A.dylib"));
    }
}
