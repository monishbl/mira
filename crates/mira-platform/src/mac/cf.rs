//! Small CoreFoundation helpers: reading `CFDictionary`s that system APIs
//! hand back (window lists, session info) without caring about their exact
//! value types up front.

use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};

pub type Dict = CFDictionary<CFString, CFType>;

/// Borrows a dictionary someone else owns (get rule).
///
/// # Safety
/// `d` must be a valid `CFDictionaryRef` with string keys.
pub unsafe fn dict_get_rule(d: CFDictionaryRef) -> Dict {
    unsafe { Dict::wrap_under_get_rule(d) }
}

/// Takes ownership of a dictionary from a `Copy`/`Create` call.
///
/// # Safety
/// `d` must be a valid, owned `CFDictionaryRef` with string keys.
pub unsafe fn dict_create_rule(d: CFDictionaryRef) -> Dict {
    unsafe { Dict::wrap_under_create_rule(d) }
}

pub fn value(d: &Dict, key: &str) -> Option<CFType> {
    d.find(CFString::new(key)).map(|v| v.clone())
}

pub fn string(d: &Dict, key: &str) -> Option<String> {
    value(d, key)?.downcast::<CFString>().map(|s| s.to_string())
}

pub fn int(d: &Dict, key: &str) -> Option<i64> {
    value(d, key)?.downcast::<CFNumber>()?.to_i64()
}

pub fn float(d: &Dict, key: &str) -> Option<f64> {
    value(d, key)?.downcast::<CFNumber>()?.to_f64()
}

pub fn boolean(d: &Dict, key: &str) -> Option<bool> {
    let v = value(d, key)?;
    if let Some(b) = v.downcast::<CFBoolean>() {
        return Some(b.into());
    }
    v.downcast::<CFNumber>()?.to_i64().map(|n| n != 0)
}

pub fn dict(d: &Dict, key: &str) -> Option<Dict> {
    let v = value(d, key)?;
    let raw = v.downcast::<CFDictionary>()?;
    // SAFETY: a live dictionary; the get rule retains it for the wrapper.
    Some(unsafe { dict_get_rule(raw.as_concrete_TypeRef()) })
}

/// An owned `CFStringRef` (create rule) as a Rust string; null is None.
///
/// # Safety
/// `s` must be null or an owned `CFStringRef`.
pub unsafe fn take_string(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    Some(unsafe { CFString::wrap_under_create_rule(s) }.to_string())
}
