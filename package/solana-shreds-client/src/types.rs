//! Zero-extra-copy N-API value wrappers shared by Shreds and Geyser bindings.

use napi::{
    bindgen_prelude::{ToNapiValue, TypeName, Uint8ArraySlice},
    sys, Env, Result, ValueType,
};

/// Bytes that JavaScript gets as a `Uint8Array` in memory of its own. napi's `Uint8Array`
/// lends the memory of Rust instead. A worker thread that ends with messages in the queue
/// cannot take a loan any more, and napi 3.18 then never frees them.
#[derive(Default)]
pub struct Bytes(pub(crate) Vec<u8>);

impl TypeName for Bytes {
    fn type_name() -> &'static str {
        "Uint8Array"
    }

    fn value_type() -> ValueType {
        ValueType::Object
    }
}

impl ToNapiValue for Bytes {
    unsafe fn to_napi_value(env: sys::napi_env, bytes: Self) -> Result<sys::napi_value> {
        let array = Uint8ArraySlice::copy_from(&Env::from_raw(env), bytes.0)?;
        // SAFETY: the caller gives a valid `env`, and the array was made in it.
        unsafe { ToNapiValue::to_napi_value(env, array) }
    }
}

/// Zero-allocation static string wrapper for hot N-API object fields.
pub struct StaticStr(pub(crate) &'static str);

impl TypeName for StaticStr {
    fn type_name() -> &'static str {
        "string"
    }

    fn value_type() -> ValueType {
        ValueType::String
    }
}

impl ToNapiValue for StaticStr {
    unsafe fn to_napi_value(env: sys::napi_env, value: Self) -> Result<sys::napi_value> {
        let env_ref = Env::from_raw(env);
        let js_str = env_ref.create_string(value.0)?;
        // SAFETY: the caller gives a valid `env`, and `js_str` was created in it.
        unsafe { ToNapiValue::to_napi_value(env, js_str) }
    }
}
