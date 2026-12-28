//! JavaScript <-> [`crate::value::Value`] conversion, Latin-1 binary round-trip
//! helpers, and case-insensitive HTTP header `Proxy` (`phase 5 M3 design 10.3`).

use bytes::Bytes;
use rquickjs::atom::PredefinedAtom;
use rquickjs::context::EvalOptions;
use rquickjs::object::Property;
use rquickjs::{
    Array as JsArray, Ctx, Exception, Function, Object, Persistent, String as JsString, Type,
    TypedArray, Value as JsValue,
};

use crate::engine::RunState;
use crate::globals::propagate_if_fatal;
use crate::value::{MAX_VALUE_DEPTH, Value, decode_latin1};

/// Single private IIFE evaluated once during context setup before any user
/// script runs. Captures all built-in references in closure scope and returns
/// `[wrapHeaders, bytesToLatin1, isPlainObject, objectKeys]` without touching
/// `globalThis`.
const HELPERS_JS: &str = r#"(function () {
  "use strict";
  const _Uint8Array = Uint8Array;
  const _ArrayBuffer = ArrayBuffer;
  const _ArrayBufferIsView = ArrayBuffer.isView;
  const _fromCharCode = String.fromCharCode;
  const _ObjectKeys = Object.keys;
  const _ObjectCreate = Object.create;
  const _ObjectGetPrototypeOf = Object.getPrototypeOf;
  const _ObjectPrototype = Object.prototype;
  const _ObjectProtoToString = Object.prototype.toString;
  const _ObjectProtoHasOwn = Object.prototype.hasOwnProperty;
  const _ObjectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  const _ArrayIsArray = Array.isArray;
  const _Proxy = Proxy;
  const _ReflectApply = Reflect.apply;
  const _ReflectGet = Reflect.get;
  const _ReflectSet = Reflect.set;
  const _ReflectHas = Reflect.has;
  const _ReflectDeleteProperty = Reflect.deleteProperty;
  const _ReflectOwnKeys = Reflect.ownKeys;
  const _ReflectGetOwnPropertyDescriptor = Reflect.getOwnPropertyDescriptor;
  const _ReflectDefineProperty = Reflect.defineProperty;
  const _toLowerCase = String.prototype.toLowerCase;
  const _arrayPush = Array.prototype.push;
  const _arrayJoin = Array.prototype.join;
  const _TypeError = TypeError;
  const _TypeErrorProto = TypeError.prototype;
  const _WeakSet = WeakSet;
  const _weakSetAdd = WeakSet.prototype.add;
  const _weakSetHas = WeakSet.prototype.has;
  const _headerProxies = new _WeakSet();
  const _taProto = _ObjectGetPrototypeOf(_Uint8Array.prototype);
  const _taToStringTag = _ObjectGetOwnPropertyDescriptor(_taProto, Symbol.toStringTag).get;
  const _taBuffer = _ObjectGetOwnPropertyDescriptor(_taProto, "buffer").get;
  const _taByteOffset = _ObjectGetOwnPropertyDescriptor(_taProto, "byteOffset").get;
  const _taByteLength = _ObjectGetOwnPropertyDescriptor(_taProto, "byteLength").get;
  const _abByteLength = _ObjectGetOwnPropertyDescriptor(_ArrayBuffer.prototype, "byteLength").get;
  const _abDetached = _ObjectGetOwnPropertyDescriptor(_ArrayBuffer.prototype, "detached").get;
  const _empty = [];
  const _CHUNK = 8192;

  function lower(prop) {
    return _ReflectApply(_toLowerCase, prop, _empty);
  }

  function hasOwn(obj, key) {
    return _ReflectApply(_ObjectProtoHasOwn, obj, [key]);
  }

  function dataDesc(value) {
    const desc = _ObjectCreate(null);
    desc.value = value;
    desc.writable = true;
    desc.enumerable = true;
    desc.configurable = true;
    return desc;
  }

  function wrapHeaders(raw) {
    const target = {};
    const keys = _ObjectKeys(raw);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const lk = lower(k);
      _ReflectDefineProperty(target, lk, dataDesc(_ReflectGet(raw, k, raw)));
    }
    const handler = _ObjectCreate(null);
    handler.get = function (t, prop, receiver) {
      if (typeof prop === "string") {
        const lk = lower(prop);
        if (hasOwn(t, lk)) {
          return _ReflectGet(t, lk, receiver);
        }
        return _ReflectGet(t, prop, receiver);
      }
      return _ReflectGet(t, prop, receiver);
    };
    handler.set = function (t, prop, value, receiver) {
      if (typeof prop === "string") {
        const lk = lower(prop);
        if (lk === "__proto__") {
          return _ReflectDefineProperty(t, lk, dataDesc(value));
        }
        return _ReflectSet(t, lk, value, t);
      }
      return _ReflectSet(t, prop, value, receiver);
    };
    handler.has = function (t, prop) {
      if (typeof prop === "string") {
        const lk = lower(prop);
        return hasOwn(t, lk) || _ReflectHas(t, prop);
      }
      return _ReflectHas(t, prop);
    };
    handler.deleteProperty = function (t, prop) {
      if (typeof prop === "string") {
        return _ReflectDeleteProperty(t, lower(prop));
      }
      return _ReflectDeleteProperty(t, prop);
    };
    handler.ownKeys = function (t) {
      return _ReflectOwnKeys(t);
    };
    handler.getOwnPropertyDescriptor = function (t, prop) {
      if (typeof prop === "string") {
        return _ReflectGetOwnPropertyDescriptor(t, lower(prop));
      }
      return _ReflectGetOwnPropertyDescriptor(t, prop);
    };
    handler.defineProperty = function (t, prop, descriptor) {
      if (typeof prop === "string") {
        return _ReflectDefineProperty(t, lower(prop), descriptor);
      }
      return _ReflectDefineProperty(t, prop, descriptor);
    };
    const proxy = new _Proxy(target, handler);
    _ReflectApply(_weakSetAdd, _headerProxies, [proxy]);
    return proxy;
  }

  function isTypeError(err) {
    return typeof err === "object" && err !== null && _ObjectGetPrototypeOf(err) === _TypeErrorProto;
  }

  function bytesToLatin1(val) {
    let buf;
    let byteOffset = 0;
    let byteLength = 0;
    if (_ReflectApply(_taToStringTag, val, _empty) === "Uint8Array") {
      buf = _ReflectApply(_taBuffer, val, _empty);
      let isAb = false;
      let detached = false;
      try {
        detached = _ReflectApply(_abDetached, buf, _empty);
        isAb = true;
      } catch (e) {
        if (!isTypeError(e)) {
          throw e;
        }
      }
      if (isAb && detached) {
        throw new _TypeError("ArrayBuffer is detached");
      }
      byteOffset = _ReflectApply(_taByteOffset, val, _empty);
      byteLength = _ReflectApply(_taByteLength, val, _empty);
    } else {
      let isAb = false;
      let detached = false;
      try {
        detached = _ReflectApply(_abDetached, val, _empty);
        isAb = true;
      } catch (e) {
        if (!isTypeError(e)) {
          throw e;
        }
      }
      if (!isAb) {
        return null;
      }
      if (detached) {
        throw new _TypeError("ArrayBuffer is detached");
      }
      buf = val;
      byteLength = _ReflectApply(_abByteLength, val, _empty);
    }
    if (byteLength === 0) {
      return "";
    }
    const parts = [];
    for (let offset = 0; offset < byteLength; offset += _CHUNK) {
      const len = byteLength - offset < _CHUNK ? byteLength - offset : _CHUNK;
      const chunk = new _Uint8Array(buf, byteOffset + offset, len);
      _ReflectApply(_arrayPush, parts, [_ReflectApply(_fromCharCode, null, chunk)]);
    }
    return _ReflectApply(_arrayJoin, parts, [""]);
  }

  function isPlainObject(val) {
    if (typeof val !== "object" || val === null) {
      return false;
    }
    if (_ReflectApply(_weakSetHas, _headerProxies, [val])) {
      return true;
    }
    if (_ArrayIsArray(val) || _ArrayBufferIsView(val)) {
      return false;
    }
    const proto = _ObjectGetPrototypeOf(val);
    if (proto !== _ObjectPrototype && proto !== null) {
      return false;
    }
    return _ReflectApply(_ObjectProtoToString, val, _empty) === "[object Object]";
  }

  function objectKeys(val) {
    return _ObjectKeys(val);
  }

  return [wrapHeaders, bytesToLatin1, isPlainObject, objectKeys];
})()"#;

/// Per-context private JS conversion helpers evaluated from a single IIFE and
/// never attached to `globalThis`.
pub(crate) struct JsHelpers<'js> {
    pub(crate) wrap_headers: Function<'js>,
    pub(crate) bytes_to_latin1: Function<'js>,
    is_plain_object: Function<'js>,
    object_keys: Function<'js>,
}

/// Persistent handles for [`JsHelpers`] stored in [`RunState`] across event
/// loop ticks and cleared inside `ctx.with` before `Context` drops.
#[derive(Clone)]
pub(crate) struct PersistentHelpers {
    wrap_headers: Persistent<Function<'static>>,
    bytes_to_latin1: Persistent<Function<'static>>,
    is_plain_object: Persistent<Function<'static>>,
    object_keys: Persistent<Function<'static>>,
}

impl<'js> JsHelpers<'js> {
    pub(crate) fn save(&self, ctx: &Ctx<'js>) -> PersistentHelpers {
        PersistentHelpers {
            wrap_headers: Persistent::save(ctx, self.wrap_headers.clone()),
            bytes_to_latin1: Persistent::save(ctx, self.bytes_to_latin1.clone()),
            is_plain_object: Persistent::save(ctx, self.is_plain_object.clone()),
            object_keys: Persistent::save(ctx, self.object_keys.clone()),
        }
    }
}

impl PersistentHelpers {
    pub(crate) fn restore<'js>(&self, ctx: &Ctx<'js>) -> rquickjs::Result<JsHelpers<'js>> {
        Ok(JsHelpers {
            wrap_headers: self.wrap_headers.clone().restore(ctx)?,
            bytes_to_latin1: self.bytes_to_latin1.clone().restore(ctx)?,
            is_plain_object: self.is_plain_object.clone().restore(ctx)?,
            object_keys: self.object_keys.clone().restore(ctx)?,
        })
    }
}

/// Outcome error when converting a `$done` JS value into [`Value`].
pub(crate) enum JsConvertError {
    Unusable(String),
    Fatal(rquickjs::Error),
}

/// Evaluates the private IIFE once per context to capture untouched built-ins.
pub(crate) fn init_helpers<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<JsHelpers<'js>> {
    let mut opts = EvalOptions::default();
    opts.global = true;
    opts.strict = true;
    opts.promise = false;
    opts.filename = Some("<rurge:convert>".to_string());
    let arr: JsArray<'js> = ctx.eval_with_options(HELPERS_JS.as_bytes(), opts)?;
    let wrap_headers: Function<'js> = arr.get(0)?;
    let bytes_to_latin1: Function<'js> = arr.get(1)?;
    let is_plain_object: Function<'js> = arr.get(2)?;
    let object_keys: Function<'js> = arr.get(3)?;
    Ok(JsHelpers {
        wrap_headers,
        bytes_to_latin1,
        is_plain_object,
        object_keys,
    })
}

/// Converts a host [`Value`] into a QuickJS value.
///
/// [`Value::Bytes`] uses the safe [`TypedArray::<u8>::new_copy`] constructor
/// (`phase 5 design P5-D6`).
pub(crate) fn value_to_js<'js>(ctx: &Ctx<'js>, val: &Value) -> rquickjs::Result<JsValue<'js>> {
    match val {
        Value::Null => Ok(JsValue::new_null(ctx.clone())),
        Value::Bool(b) => Ok(JsValue::new_bool(ctx.clone(), *b)),
        Value::Number(n) => {
            if n.is_sign_negative() && *n == 0.0 {
                Ok(JsValue::new_float(ctx.clone(), *n))
            } else {
                Ok(JsValue::new_number(ctx.clone(), *n))
            }
        }
        Value::String(s) => Ok(JsString::from_str(ctx.clone(), s)?.into_value()),
        Value::Bytes(bytes) => {
            Ok(TypedArray::<u8>::new_copy(ctx.clone(), bytes.as_ref())?.into_value())
        }
        Value::Array(items) => {
            let arr = JsArray::new(ctx.clone())?;
            for (idx, item) in items.iter().enumerate() {
                let js_item = value_to_js(ctx, item)?;
                arr.set(idx, js_item)?;
            }
            Ok(arr.into_value())
        }
        Value::Object(entries) => {
            let obj = Object::new(ctx.clone())?;
            for (key, entry_val) in entries {
                let js_val = value_to_js(ctx, entry_val)?;
                obj.prop(
                    key.as_str(),
                    Property::from(js_val)
                        .writable()
                        .enumerable()
                        .configurable(),
                )?;
            }
            Ok(obj.into_value())
        }
    }
}

/// Wraps `obj[key]` in the case-insensitive header `Proxy` when the field is a
/// plain object (object mode), leaving `Array` (`full-header-mode`) and absent
/// fields untouched.
pub(crate) fn wrap_headers_field<'js>(
    _ctx: &Ctx<'js>,
    helpers: &JsHelpers<'js>,
    obj: &Object<'js>,
    key: &str,
) -> rquickjs::Result<()> {
    if !obj.contains_key(key)? {
        return Ok(());
    }
    let field: JsValue<'js> = obj.get(key)?;
    if field.is_array() {
        return Ok(());
    }
    let is_plain: bool = helpers.is_plain_object.call((field.clone(),))?;
    if !is_plain {
        return Ok(());
    }
    let proxied: JsValue<'js> = helpers.wrap_headers.call((field,))?;
    obj.prop(
        key,
        Property::from(proxied)
            .writable()
            .enumerable()
            .configurable(),
    )
}

/// Converts the first argument of `$done(...)` into a host [`Value`].
///
/// `$done()`, `$done(undefined)`, and `$done(null)` all yield an empty
/// [`Value::Object`] (`phase 5 M3 design 10.1`).
pub(crate) fn js_to_done_value<'js>(
    ctx: &Ctx<'js>,
    helpers: &JsHelpers<'js>,
    val: Option<JsValue<'js>>,
    state: &RunState,
) -> Result<Value, JsConvertError> {
    let Some(val) = val else {
        return Ok(Value::Object(Vec::new()));
    };
    if val.is_undefined() || val.is_null() {
        return Ok(Value::Object(Vec::new()));
    }
    let mut ancestors = Vec::new();
    js_to_value(ctx, helpers, val, 0, &mut ancestors, state)
}

fn map_js_err<'js>(
    ctx: &Ctx<'js>,
    err: rquickjs::Error,
    state: &RunState,
    reason: &str,
) -> JsConvertError {
    if let Some(fatal) = propagate_if_fatal(ctx, err, state) {
        JsConvertError::Fatal(fatal)
    } else {
        JsConvertError::Unusable(reason.to_string())
    }
}

fn array_len<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    state: &RunState,
) -> Result<usize, JsConvertError> {
    let len_val: JsValue<'js> = obj
        .get(PredefinedAtom::Length)
        .map_err(|err| map_js_err(ctx, err, state, "failed to read array length"))?;
    let Some(num) = len_val.as_number() else {
        return Err(JsConvertError::Unusable("invalid array length".to_string()));
    };
    if !num.is_finite() || num < 0.0 || num.fract() != 0.0 || num > (u32::MAX as f64) {
        return Err(JsConvertError::Unusable("invalid array length".to_string()));
    }
    usize::try_from(num as u64)
        .map_err(|_| JsConvertError::Unusable("invalid array length".to_string()))
}

fn try_extract_bytes<'js>(
    ctx: &Ctx<'js>,
    helpers: &JsHelpers<'js>,
    val: JsValue<'js>,
    state: &RunState,
) -> Result<Option<Bytes>, JsConvertError> {
    let latin1_val: JsValue<'js> = helpers
        .bytes_to_latin1
        .call((val,))
        .map_err(|err| map_js_err(ctx, err, state, "cannot read binary buffer"))?;
    if latin1_val.is_null() || latin1_val.is_undefined() {
        return Ok(None);
    }
    let Some(js_str) = latin1_val.as_string() else {
        return Err(JsConvertError::Unusable(
            "cannot read binary buffer".to_string(),
        ));
    };
    let text = js_str
        .to_string()
        .map_err(|err| map_js_err(ctx, err, state, "cannot decode binary buffer"))?;
    let bytes = decode_latin1(&text)
        .ok_or_else(|| JsConvertError::Unusable("cannot decode binary buffer".to_string()))?;
    Ok(Some(Bytes::from(bytes)))
}

fn js_to_value<'js>(
    ctx: &Ctx<'js>,
    helpers: &JsHelpers<'js>,
    val: JsValue<'js>,
    depth: usize,
    ancestors: &mut Vec<JsValue<'js>>,
    state: &RunState,
) -> Result<Value, JsConvertError> {
    if state.interrupted() {
        return Err(JsConvertError::Fatal(Exception::throw_internal(
            ctx,
            "interrupted",
        )));
    }
    if depth > MAX_VALUE_DEPTH {
        return Err(JsConvertError::Unusable(format!(
            "value exceeds maximum depth of {MAX_VALUE_DEPTH}"
        )));
    }

    match val.type_of() {
        Type::Null => Ok(Value::Null),
        Type::Bool => Ok(Value::Bool(val.as_bool().unwrap_or(false))),
        Type::Int | Type::Float => Ok(Value::Number(val.as_number().unwrap_or(0.0))),
        Type::String => {
            let s = val.as_string().expect("Type::String must be string");
            let text = s
                .to_string()
                .map_err(|err| map_js_err(ctx, err, state, "string is not valid UTF-8"))?;
            Ok(Value::String(text))
        }
        Type::Symbol => Err(JsConvertError::Unusable(
            "unsupported value type: symbol".to_string(),
        )),
        Type::BigInt => Err(JsConvertError::Unusable(
            "unsupported value type: bigint".to_string(),
        )),
        Type::Function | Type::Constructor => Err(JsConvertError::Unusable(
            "unsupported value type: function".to_string(),
        )),
        Type::Promise => Err(JsConvertError::Unusable(
            "unsupported value type: promise".to_string(),
        )),
        Type::Exception => Err(JsConvertError::Unusable(
            "unsupported value type: error".to_string(),
        )),
        Type::Array => js_to_array(ctx, helpers, val, depth, ancestors, state),
        Type::Object | Type::Proxy => {
            js_to_object_or_bytes(ctx, helpers, val, depth, ancestors, state)
        }
        Type::Undefined | Type::Uninitialized | Type::Module | Type::Unknown => Err(
            JsConvertError::Unusable("unsupported value type".to_string()),
        ),
    }
}

fn js_to_array<'js>(
    ctx: &Ctx<'js>,
    helpers: &JsHelpers<'js>,
    val: JsValue<'js>,
    depth: usize,
    ancestors: &mut Vec<JsValue<'js>>,
    state: &RunState,
) -> Result<Value, JsConvertError> {
    if depth >= MAX_VALUE_DEPTH {
        return Err(JsConvertError::Unusable(format!(
            "value exceeds maximum depth of {MAX_VALUE_DEPTH}"
        )));
    }
    if ancestors.contains(&val) {
        return Err(JsConvertError::Unusable(
            "circular reference in value".to_string(),
        ));
    }
    let Some(arr) = val.clone().into_array() else {
        return Err(JsConvertError::Unusable("expected array".to_string()));
    };
    let len = array_len(ctx, arr.as_object(), state)?;
    ancestors.push(val);
    let mut items = Vec::with_capacity(len.min(1024));
    for i in 0..len {
        if (i & 255) == 0 && state.interrupted() {
            ancestors.pop();
            return Err(JsConvertError::Fatal(Exception::throw_internal(
                ctx,
                "interrupted",
            )));
        }
        let elem: JsValue<'js> = match arr.get(i) {
            Ok(v) => v,
            Err(err) => {
                ancestors.pop();
                return Err(map_js_err(ctx, err, state, "failed to read array element"));
            }
        };
        if elem.is_undefined() {
            items.push(Value::Null);
        } else {
            let converted = match js_to_value(ctx, helpers, elem, depth + 1, ancestors, state) {
                Ok(v) => v,
                Err(err) => {
                    ancestors.pop();
                    return Err(err);
                }
            };
            items.push(converted);
        }
    }
    ancestors.pop();
    Ok(Value::Array(items))
}

fn js_to_object_or_bytes<'js>(
    ctx: &Ctx<'js>,
    helpers: &JsHelpers<'js>,
    val: JsValue<'js>,
    depth: usize,
    ancestors: &mut Vec<JsValue<'js>>,
    state: &RunState,
) -> Result<Value, JsConvertError> {
    let Some(obj) = val.as_object() else {
        return Err(JsConvertError::Unusable(
            "unsupported value type".to_string(),
        ));
    };

    // Fast path for Uint8Array using QuickJS internal class tag (safe, zero JS
    // exceptions on non-TypedArray objects, immune to prototype mutation).
    if obj.is_typed_array::<u8>() {
        return match try_extract_bytes(ctx, helpers, val, state)? {
            Some(bytes) => Ok(Value::Bytes(bytes)),
            None => Err(JsConvertError::Unusable(
                "cannot read binary buffer".to_string(),
            )),
        };
    }

    let is_plain: bool = helpers
        .is_plain_object
        .call((val.clone(),))
        .map_err(|err| map_js_err(ctx, err, state, "failed to inspect object"))?;
    if !is_plain {
        return match try_extract_bytes(ctx, helpers, val, state)? {
            Some(bytes) => Ok(Value::Bytes(bytes)),
            None => Err(JsConvertError::Unusable(
                "unsupported object type".to_string(),
            )),
        };
    }

    if depth >= MAX_VALUE_DEPTH {
        return Err(JsConvertError::Unusable(format!(
            "value exceeds maximum depth of {MAX_VALUE_DEPTH}"
        )));
    }
    if ancestors.contains(&val) {
        return Err(JsConvertError::Unusable(
            "circular reference in value".to_string(),
        ));
    }

    let keys_val: JsValue<'js> = helpers
        .object_keys
        .call((val.clone(),))
        .map_err(|err| map_js_err(ctx, err, state, "failed to enumerate object keys"))?;
    let Some(keys_arr) = keys_val.into_array() else {
        return Err(JsConvertError::Unusable(
            "failed to enumerate object keys".to_string(),
        ));
    };
    let len = array_len(ctx, keys_arr.as_object(), state)?;
    ancestors.push(val.clone());
    let mut entries = Vec::with_capacity(len.min(64));
    for i in 0..len {
        if (i & 255) == 0 && state.interrupted() {
            ancestors.pop();
            return Err(JsConvertError::Fatal(Exception::throw_internal(
                ctx,
                "interrupted",
            )));
        }
        let key_val: JsValue<'js> = match keys_arr.get(i) {
            Ok(v) => v,
            Err(err) => {
                ancestors.pop();
                return Err(map_js_err(ctx, err, state, "failed to read object key"));
            }
        };
        let Some(key_js_str) = key_val.as_string() else {
            ancestors.pop();
            return Err(JsConvertError::Unusable(
                "object key is not a string".to_string(),
            ));
        };
        let key = match key_js_str.to_string() {
            Ok(s) => s,
            Err(err) => {
                ancestors.pop();
                return Err(map_js_err(ctx, err, state, "object key is not valid UTF-8"));
            }
        };
        let prop_val: JsValue<'js> = match obj.get(key_js_str.clone()) {
            Ok(v) => v,
            Err(err) => {
                ancestors.pop();
                return Err(map_js_err(
                    ctx,
                    err,
                    state,
                    "failed to read object property",
                ));
            }
        };
        if prop_val.is_undefined() {
            continue;
        }
        let converted = match js_to_value(ctx, helpers, prop_val, depth + 1, ancestors, state) {
            Ok(v) => v,
            Err(err) => {
                ancestors.pop();
                return Err(err);
            }
        };
        entries.push((key, converted));
    }
    ancestors.pop();
    Ok(Value::Object(entries))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    use bytes::Bytes;
    use rurge_config::reach::Reach;
    use rurge_config::rule::Pattern;
    use rurge_config::script::{HttpScript, MaxSize, Script, ScriptKind, ScriptSource};
    use rurge_config::span::Span;

    use crate::engine::{Environment, Input, QuickJs, REPORT_LOG_LINES, Report, ScriptJob};
    use crate::log_capture::LogCapture;
    use crate::logs::{CUT, Logs, RECORD_MAX};
    use crate::runner::{Executor, Outcome, Runner, Submission};
    use crate::store::Store;
    use crate::value::Value;

    fn test_env() -> Environment {
        Environment {
            system: "macOS".to_string(),
            surge_version: "5.7.0".to_string(),
            surge_build: "5007000".to_string(),
            language: "en-US".to_string(),
            device_model: "x86_64".to_string(),
        }
    }

    fn make_executor(dir: &Path, memory_limit: usize) -> QuickJs {
        QuickJs::new(
            Arc::new(Store::open(dir.join("scripts/store"))),
            Arc::new(Logs::open(dir.join("scripts/logs"))),
            test_env(),
            memory_limit,
        )
    }

    fn http_script_spec(binary_body_mode: bool, full_header_mode: bool) -> HttpScript {
        HttpScript {
            pattern: Pattern::new("^https?://").unwrap(),
            requires_body: true,
            max_size: MaxSize::Bytes(1024 * 1024),
            binary_body_mode,
            full_header_mode,
        }
    }

    fn make_job(
        name: &str,
        kind: ScriptKind,
        path: PathBuf,
        debug: bool,
        code: &str,
        input: Input,
    ) -> ScriptJob {
        ScriptJob {
            script: Arc::new(Script {
                name: name.to_string(),
                kind,
                source: ScriptSource::Local {
                    written: path.file_name().unwrap().to_string_lossy().into_owned(),
                    path,
                },
                timeout: Duration::from_secs(5),
                argument: None,
                debug,
                reach: Reach::Anywhere,
                span: Span::new(Arc::from(Path::new("test.conf")), 1),
            }),
            text: Some(Arc::from(code)),
            input,
            report: Arc::new(Report::default()),
        }
    }

    fn make_rule_job(name: &str, code: &str, request: Value) -> ScriptJob {
        make_job(
            name,
            ScriptKind::Rule,
            PathBuf::from(format!("{name}.js")),
            false,
            code,
            Input::Rule { request },
        )
    }

    fn run_with_runner(
        executor: Arc<QuickJs>,
        job: ScriptJob,
        timeout: Duration,
    ) -> (Outcome, Duration, Arc<Report>) {
        let report = Arc::clone(&job.report);
        let runner = Runner::new(
            NonZeroUsize::new(1).unwrap(),
            executor,
            Arc::new(AtomicBool::new(true)),
        )
        .expect("spawn worker");
        let name: Arc<str> = Arc::from(job.script.name.as_str());
        let kind = job.script.kind.name();
        let started = Instant::now();
        let handle = runner.submit(Submission {
            name,
            kind,
            timeout,
            job,
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let outcome = rt.block_on(async {
            tokio::time::timeout(timeout + Duration::from_secs(5), handle)
                .await
                .expect("runner did not return outcome in time")
        });
        let elapsed = started.elapsed();
        runner.close(Duration::from_secs(2));
        (outcome, elapsed, report)
    }

    fn take_result(report: &Report) -> Option<Result<Value, String>> {
        report.result.lock().unwrap().clone()
    }

    fn script_log_file(dir: &Path, script_name: &str) -> PathBuf {
        let file = crate::files::file_name(script_name, &format!("name:{script_name}"));
        dir.join("scripts/logs").join(format!("{file}.log"))
    }

    fn until(limit: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if pred() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn value_round_trip_covers_all_seven_kinds_and_undefined_rules() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. All seven Value kinds round-trip through Input::Rule ($request) -> $done.
        let input_req = Value::Object(vec![
            ("nullVal".to_string(), Value::Null),
            ("boolTrue".to_string(), Value::Bool(true)),
            ("boolFalse".to_string(), Value::Bool(false)),
            ("intVal".to_string(), Value::Number(42.0)),
            ("floatVal".to_string(), Value::Number(-3.25)),
            (
                "strVal".to_string(),
                Value::String("hello-\u{4E2D}\u{6587}".to_string()),
            ),
            (
                "bytesVal".to_string(),
                Value::Bytes(Bytes::from_static(&[0, 1, 127, 128, 255])),
            ),
            ("emptyBytes".to_string(), Value::Bytes(Bytes::new())),
            (
                "arrVal".to_string(),
                Value::Array(vec![
                    Value::Number(1.0),
                    Value::Null,
                    Value::String("x".to_string()),
                ]),
            ),
            (
                "nestedObj".to_string(),
                Value::Object(vec![
                    ("z".to_string(), Value::Number(1.0)),
                    ("a".to_string(), Value::Number(2.0)),
                    ("m".to_string(), Value::Number(3.0)),
                ]),
            ),
        ]);
        let code = r#"
            if ($request.nullVal !== null) throw new Error("bad nullVal");
            if ($request.boolTrue !== true || $request.boolFalse !== false) throw new Error("bad bool");
            if ($request.intVal !== 42 || $request.floatVal !== -3.25) throw new Error("bad num");
            if ($request.strVal !== "hello-\u4e2d\u6587") throw new Error("bad str");
            if (!($request.bytesVal instanceof Uint8Array) || $request.bytesVal.length !== 5) {
                throw new Error("bad bytesVal");
            }
            if (!($request.emptyBytes instanceof Uint8Array) || $request.emptyBytes.length !== 0) {
                throw new Error("bad emptyBytes");
            }
            const nullProto = Object.create(null);
            nullProto.k = "from-null-proto";
            nullProto.omitted = undefined;
            const shared = { tag: "dag" };
            const backing = new Uint8Array([10, 20, 30, 40, 50]);
            const sub = backing.subarray(2, 4);
            const ab = new Uint8Array([7, 8, 9]).buffer;
            $done({
                nullVal: $request.nullVal,
                boolTrue: $request.boolTrue,
                boolFalse: $request.boolFalse,
                intVal: $request.intVal,
                floatVal: $request.floatVal,
                strVal: $request.strVal,
                bytesVal: $request.bytesVal,
                emptyBytes: $request.emptyBytes,
                subBytes: sub,
                abBytes: ab,
                arrWithUndef: [1, undefined, "a", null],
                skippedUndef: undefined,
                ordered: { z: 1, a: 2, m: 3 },
                nullProto: nullProto,
                dag1: shared,
                dag2: shared,
            });
        "#;
        let (outcome, _, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job("round_trip", code, input_req),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        let expected = Value::Object(vec![
            ("nullVal".to_string(), Value::Null),
            ("boolTrue".to_string(), Value::Bool(true)),
            ("boolFalse".to_string(), Value::Bool(false)),
            ("intVal".to_string(), Value::Number(42.0)),
            ("floatVal".to_string(), Value::Number(-3.25)),
            (
                "strVal".to_string(),
                Value::String("hello-\u{4E2D}\u{6587}".to_string()),
            ),
            (
                "bytesVal".to_string(),
                Value::Bytes(Bytes::from_static(&[0, 1, 127, 128, 255])),
            ),
            ("emptyBytes".to_string(), Value::Bytes(Bytes::new())),
            (
                "subBytes".to_string(),
                Value::Bytes(Bytes::from_static(&[30, 40])),
            ),
            (
                "abBytes".to_string(),
                Value::Bytes(Bytes::from_static(&[7, 8, 9])),
            ),
            (
                "arrWithUndef".to_string(),
                Value::Array(vec![
                    Value::Number(1.0),
                    Value::Null,
                    Value::String("a".to_string()),
                    Value::Null,
                ]),
            ),
            (
                "ordered".to_string(),
                Value::Object(vec![
                    ("z".to_string(), Value::Number(1.0)),
                    ("a".to_string(), Value::Number(2.0)),
                    ("m".to_string(), Value::Number(3.0)),
                ]),
            ),
            (
                "nullProto".to_string(),
                Value::Object(vec![(
                    "k".to_string(),
                    Value::String("from-null-proto".to_string()),
                )]),
            ),
            (
                "dag1".to_string(),
                Value::Object(vec![("tag".to_string(), Value::String("dag".to_string()))]),
            ),
            (
                "dag2".to_string(),
                Value::Object(vec![("tag".to_string(), Value::String("dag".to_string()))]),
            ),
        ]);
        assert_eq!(take_result(&report), Some(Ok(expected)));

        // 2. $done(), $done(undefined), and $done(null) all produce empty Value::Object.
        for (label, script) in [
            ("done_empty", "$done();"),
            ("done_undef", "$done(undefined);"),
            ("done_null", "$done(null);"),
        ] {
            let (outcome, _, report) = run_with_runner(
                Arc::clone(&executor),
                make_rule_job(label, script, Value::Object(vec![])),
                Duration::from_secs(5),
            );
            assert_eq!(outcome, Outcome::Done, "{label}");
            assert_eq!(
                take_result(&report),
                Some(Ok(Value::Object(vec![]))),
                "{label}"
            );
        }
    }

    #[test]
    fn js_to_value_rejects_depth_over_32_cycles_and_unsupported_types() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 32 nested objects wrapping a primitive succeeds.
        let depth32_ok = r#"
            let v = "leaf";
            for (let i = 0; i < 32; i++) v = { a: v };
            $done(v);
        "#;
        let (outcome, _, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job("depth32_ok", depth32_ok, Value::Object(vec![])),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        assert!(matches!(take_result(&report), Some(Ok(Value::Object(_)))));

        // 32 nested empty objects also succeeds.
        let depth32_empty_ok = r#"
            let v = {};
            for (let i = 0; i < 31; i++) v = { a: v };
            $done(v);
        "#;
        let (outcome, _, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job("depth32_empty_ok", depth32_empty_ok, Value::Object(vec![])),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        assert!(matches!(take_result(&report), Some(Ok(Value::Object(_)))));

        // 33 nested objects fails with depth reason.
        for (label, script) in [
            (
                "depth33_leaf",
                "let v = 'leaf'; for (let i = 0; i < 33; i++) v = { a: v }; $done(v);",
            ),
            (
                "depth33_empty",
                "let v = {}; for (let i = 0; i < 32; i++) v = { a: v }; $done(v);",
            ),
            (
                "depth33_array",
                "let v = 1; for (let i = 0; i < 33; i++) v = [v]; $done(v);",
            ),
        ] {
            let (outcome, _, report) = run_with_runner(
                Arc::clone(&executor),
                make_rule_job(label, script, Value::Object(vec![])),
                Duration::from_secs(5),
            );
            assert_eq!(outcome, Outcome::Done, "{label}");
            let res = take_result(&report);
            match res {
                Some(Err(reason)) => assert!(
                    reason.contains("maximum depth of 32"),
                    "{label}: unexpected reason {reason:?}"
                ),
                other => panic!("{label}: expected Err, got {other:?}"),
            }
        }

        // Cycles and unsupported types all produce Some(Err(reason)) with no secret leaks.
        let cases: &[(&str, &str)] = &[
            ("cycle_obj", "const c = {}; c.self = c; $done(c);"),
            ("cycle_arr", "const a = []; a.push(a); $done(a);"),
            ("fn_val", "$done({ f: () => 1 });"),
            ("symbol_val", "$done({ s: Symbol('x') });"),
            ("bigint_val", "$done({ n: BigInt(1) });"),
            ("date_val", "$done({ d: new Date() });"),
            ("map_val", "$done({ m: new Map() });"),
            ("set_val", "$done({ s: new Set() });"),
            ("regexp_val", "$done({ r: new RegExp('a') });"),
            ("error_val", "$done({ e: new Error('S3CR3T-err') });"),
            ("promise_val", "$done({ p: Promise.resolve(1) });"),
            ("weakmap_val", "$done({ w: new WeakMap() });"),
            ("weakset_val", "$done({ w: new WeakSet() });"),
            ("int32_val", "$done({ t: new Int32Array(2) });"),
            ("u8c_val", "$done({ t: new Uint8ClampedArray(2) });"),
            (
                "dataview_val",
                "$done({ d: new DataView(new ArrayBuffer(2)) });",
            ),
            (
                "detached_ab",
                "const ab = new ArrayBuffer(4); ab.transfer(); $done({ b: ab });",
            ),
            (
                "detached_u8",
                "const ab = new ArrayBuffer(4); const u = new Uint8Array(ab); ab.transfer(); $done({ b: u });",
            ),
            (
                "throwing_getter",
                "$done({ get bad() { throw new Error('S3CR3T-getter'); } });",
            ),
        ];
        for (label, script) in cases {
            let (outcome, _, report) = run_with_runner(
                Arc::clone(&executor),
                make_rule_job(label, script, Value::Object(vec![])),
                Duration::from_secs(5),
            );
            assert_eq!(outcome, Outcome::Done, "{label}");
            match take_result(&report) {
                Some(Err(reason)) => {
                    assert!(!reason.is_empty(), "{label}: empty reason");
                    assert!(
                        !reason.contains("S3CR3T"),
                        "{label}: reason leaked secret: {reason:?}"
                    );
                }
                other => panic!("{label}: expected Err, got {other:?}"),
            }
        }
    }

    #[test]
    fn bytes_latin1_round_trip_preserves_all_256_bytes_and_large_body_without_leaking_helpers() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        let all_256: Vec<u8> = (0u8..=255u8).collect();
        let large_body: Vec<u8> = (0usize..128 * 1024 + 37)
            .map(|i| ((i.wrapping_mul(131).wrapping_add(i >> 8).wrapping_add(17)) & 0xff) as u8)
            .collect();
        let expected_sub = large_body[13..13 + 256].to_vec();

        let input = Input::HttpRequest {
            request: Value::Object(vec![
                (
                    "all256".to_string(),
                    Value::Bytes(Bytes::from(all_256.clone())),
                ),
                (
                    "body".to_string(),
                    Value::Bytes(Bytes::from(large_body.clone())),
                ),
                ("headers".to_string(), Value::Object(vec![])),
            ]),
        };
        let code = r#"
            const names = Object.getOwnPropertyNames(globalThis);
            for (const forbidden of [
                "wrapHeaders",
                "bytesToLatin1",
                "isPlainObject",
                "objectKeys",
                "_headerProxies",
                "__rurgeHelpers",
            ]) {
                if (names.includes(forbidden)) {
                    throw new Error("helper leaked onto globalThis: " + forbidden);
                }
            }
            if (!($request.all256 instanceof Uint8Array) || $request.all256.length !== 256) {
                throw new Error("all256 not Uint8Array(256)");
            }
            for (let i = 0; i < 256; i++) {
                if ($request.all256[i] !== i) {
                    throw new Error("mismatch at byte " + i);
                }
            }
            if (!($request.body instanceof Uint8Array) || $request.body.length !== 131109) {
                throw new Error("body length mismatch: " + $request.body.length);
            }
            const all256 = $request.all256;
            const body = $request.body;
            const bodyBuf = body.buffer;
            const sub = body.subarray(13, 13 + 256);

            // Tamper with built-ins before calling $done.
            String.fromCharCode = () => "hacked";
            Object.keys = () => [];
            Uint8Array = null;
            ArrayBuffer = null;
            Array.isArray = () => false;
            Object.getPrototypeOf = () => null;
            String.prototype.toLowerCase = () => "HACKED";

            $done({
                all256: all256,
                bodyU8: body,
                bodyAb: bodyBuf,
                sub: sub,
            });
        "#;
        let job = make_job(
            "bytes_latin1",
            ScriptKind::HttpRequest(http_script_spec(true, false)),
            PathBuf::from("bytes_latin1.js"),
            false,
            code,
            input,
        );
        let (outcome, _, report) = run_with_runner(executor, job, Duration::from_secs(10));
        assert_eq!(outcome, Outcome::Done);
        let expected = Value::Object(vec![
            ("all256".to_string(), Value::Bytes(Bytes::from(all_256))),
            (
                "bodyU8".to_string(),
                Value::Bytes(Bytes::from(large_body.clone())),
            ),
            ("bodyAb".to_string(), Value::Bytes(Bytes::from(large_body))),
            ("sub".to_string(), Value::Bytes(Bytes::from(expected_sub))),
        ]);
        assert_eq!(take_result(&report), Some(Ok(expected)));
    }

    #[test]
    fn http_headers_proxy_is_case_insensitive_and_survives_done_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. HttpRequest object-mode headers + binaryBodyMode=true.
        let req_input = Input::HttpRequest {
            request: Value::Object(vec![
                (
                    "url".to_string(),
                    Value::String("https://example.test/api".to_string()),
                ),
                (
                    "headers".to_string(),
                    Value::Object(vec![
                        (
                            "content-type".to_string(),
                            Value::String("application/json".to_string()),
                        ),
                        (
                            "user-agent".to_string(),
                            Value::String("rurge-test/1".to_string()),
                        ),
                        ("x-keep".to_string(), Value::String("orig".to_string())),
                    ]),
                ),
            ]),
        };
        let req_code = r#"
            if ($script.binaryBodyMode !== true) {
                throw new Error("expected binaryBodyMode === true");
            }
            if (typeof $response !== "undefined" || typeof $domain !== "undefined") {
                throw new Error("unexpected extra trigger globals");
            }
            if ($request.headers["Content-Type"] !== "application/json") {
                throw new Error("case-insensitive read failed");
            }
            if ($request.headers["content-type"] !== "application/json") {
                throw new Error("lowercase read failed");
            }
            if (!("User-Agent" in $request.headers)) {
                throw new Error("in trap failed");
            }
            if (Object.getOwnPropertyDescriptor($request.headers, "Content-Type").value !== "application/json") {
                throw new Error("getOwnPropertyDescriptor trap failed");
            }
            $request.headers["X-Foo"] = "first";
            $request.headers["x-foo"] = "second";
            delete $request.headers["User-Agent"];
            if ("User-Agent" in $request.headers || "user-agent" in $request.headers) {
                throw new Error("deleteProperty trap failed");
            }
            Object.defineProperty($request.headers, "X-Def", {
                value: "defined",
                writable: true,
                enumerable: true,
                configurable: true,
            });
            const sym = Symbol("meta");
            $request.headers[sym] = "ok";
            if ($request.headers[sym] !== "ok" || !(sym in $request.headers)) {
                throw new Error("Symbol passthrough failed");
            }
            delete $request.headers[sym];
            const keys = Object.keys($request.headers);
            if (JSON.stringify(keys) !== JSON.stringify(["content-type", "x-keep", "x-foo", "x-def"])) {
                throw new Error("unexpected keys: " + JSON.stringify(keys));
            }
            // Tamper after manipulating headers; $done must still extract the Proxy cleanly.
            Object.keys = () => [];
            String.prototype.toLowerCase = () => "BROKEN";
            $done({ headers: $request.headers });
        "#;
        let req_job = make_job(
            "req_headers_proxy",
            ScriptKind::HttpRequest(http_script_spec(true, false)),
            PathBuf::from("req_headers_proxy.js"),
            false,
            req_code,
            req_input,
        );
        let (outcome, _, report) =
            run_with_runner(Arc::clone(&executor), req_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![(
                "headers".to_string(),
                Value::Object(vec![
                    (
                        "content-type".to_string(),
                        Value::String("application/json".to_string())
                    ),
                    ("x-keep".to_string(), Value::String("orig".to_string())),
                    ("x-foo".to_string(), Value::String("second".to_string())),
                    ("x-def".to_string(), Value::String("defined".to_string())),
                ]),
            )])))
        );

        // 2. HttpResponse wraps BOTH $request.headers and $response.headers; binaryBodyMode=false.
        let resp_input = Input::HttpResponse {
            request: Value::Object(vec![(
                "headers".to_string(),
                Value::Object(vec![(
                    "accept".to_string(),
                    Value::String("text/html".to_string()),
                )]),
            )]),
            response: Value::Object(vec![
                ("status".to_string(), Value::Number(200.0)),
                (
                    "headers".to_string(),
                    Value::Object(vec![
                        (
                            "content-type".to_string(),
                            Value::String("text/plain".to_string()),
                        ),
                        (
                            "cache-control".to_string(),
                            Value::String("no-cache".to_string()),
                        ),
                    ]),
                ),
            ]),
        };
        let resp_code = r#"
            if ($script.binaryBodyMode !== false) {
                throw new Error("expected binaryBodyMode === false");
            }
            if ($request.headers["Accept"] !== "text/html") {
                throw new Error("request headers proxy missing in http-response");
            }
            if ($response.headers["Content-Type"] !== "text/plain") {
                throw new Error("response headers proxy missing in http-response");
            }
            $response.headers["Cache-Control"] = "max-age=60";
            delete $response.headers["Content-Type"];
            $done({ headers: $response.headers });
        "#;
        let resp_job = make_job(
            "resp_headers_proxy",
            ScriptKind::HttpResponse(http_script_spec(false, false)),
            PathBuf::from("resp_headers_proxy.js"),
            false,
            resp_code,
            resp_input,
        );
        let (outcome, _, report) =
            run_with_runner(Arc::clone(&executor), resp_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![(
                "headers".to_string(),
                Value::Object(vec![(
                    "cache-control".to_string(),
                    Value::String("max-age=60".to_string()),
                )]),
            )])))
        );

        // 3. full-header-mode array headers are NOT wrapped in Proxy.
        let full_input = Input::HttpRequest {
            request: Value::Object(vec![(
                "headers".to_string(),
                Value::Array(vec![
                    Value::Object(vec![
                        ("field".to_string(), Value::String("set-cookie".to_string())),
                        ("value".to_string(), Value::String("a=1".to_string())),
                    ]),
                    Value::Object(vec![
                        ("field".to_string(), Value::String("set-cookie".to_string())),
                        ("value".to_string(), Value::String("b=2".to_string())),
                    ]),
                ]),
            )]),
        };
        let full_code = r#"
            if (!Array.isArray($request.headers)) {
                throw new Error("full-header-mode headers must remain an Array");
            }
            $done({ headers: $request.headers });
        "#;
        let full_job = make_job(
            "full_headers_array",
            ScriptKind::HttpRequest(http_script_spec(false, true)),
            PathBuf::from("full_headers_array.js"),
            false,
            full_code,
            full_input,
        );
        let (outcome, _, report) =
            run_with_runner(Arc::clone(&executor), full_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![(
                "headers".to_string(),
                Value::Array(vec![
                    Value::Object(vec![
                        ("field".to_string(), Value::String("set-cookie".to_string())),
                        ("value".to_string(), Value::String("a=1".to_string())),
                    ]),
                    Value::Object(vec![
                        ("field".to_string(), Value::String("set-cookie".to_string())),
                        ("value".to_string(), Value::String("b=2".to_string())),
                    ]),
                ]),
            )])))
        );

        // 4. Dns input binds $domain and binaryBodyMode is false.
        let dns_job = make_job(
            "dns_input",
            ScriptKind::Dns,
            PathBuf::from("dns_input.js"),
            false,
            r#"
                if ($domain !== "example.test" || $script.binaryBodyMode !== false) {
                    throw new Error("bad dns globals");
                }
                if (typeof $request !== "undefined" || typeof $response !== "undefined") {
                    throw new Error("unexpected http globals in dns");
                }
                $done({ address: "127.0.0.1" });
            "#,
            Input::Dns {
                domain: "example.test".to_string(),
            },
        );
        let (outcome, _, report) = run_with_runner(executor, dns_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![(
                "address".to_string(),
                Value::String("127.0.0.1".to_string()),
            )])))
        );
    }

    #[test]
    fn http_headers_proxy_handler_ignores_object_prototype_pollution() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        let input = Input::HttpRequest {
            request: Value::Object(vec![(
                "headers".to_string(),
                Value::Object(vec![
                    (
                        "content-type".to_string(),
                        Value::String("application/json".to_string()),
                    ),
                    ("user-agent".to_string(), Value::String("rurge".to_string())),
                ]),
            )]),
        };
        let code = r#"
            Object.prototype.getPrototypeOf = () => { throw new Error("polluted"); };
            if (Object.getPrototypeOf($request.headers) !== Object.prototype) {
                throw new Error("unexpected headers prototype");
            }
            if ($request.headers["Content-Type"] !== "application/json") {
                throw new Error("headers read failed under prototype pollution");
            }
            $request.headers["X-Added"] = "yes";
            if (!("x-added" in $request.headers)) {
                throw new Error("headers in trap failed under prototype pollution");
            }
            delete $request.headers["User-Agent"];
            if (JSON.stringify(Object.keys($request.headers)) !== JSON.stringify(["content-type", "x-added"])) {
                throw new Error("headers keys failed under prototype pollution");
            }
            $done({ headers: $request.headers });
        "#;
        let job = make_job(
            "headers_proto_pollution",
            ScriptKind::HttpRequest(http_script_spec(false, false)),
            PathBuf::from("headers_proto_pollution.js"),
            false,
            code,
            input,
        );
        let (outcome, _, report) = run_with_runner(executor, job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![(
                "headers".to_string(),
                Value::Object(vec![
                    (
                        "content-type".to_string(),
                        Value::String("application/json".to_string()),
                    ),
                    ("x-added".to_string(), Value::String("yes".to_string())),
                ]),
            )])))
        );
    }

    #[test]
    fn done_conversion_respects_first_call_reentrancy_and_fatal_interrupts() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. Second $done call is ignored; first value wins.
        let (outcome, _, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job(
                "second_done_ignored",
                "$done({ a: 1 }); $done({ b: 2 });",
                Value::Object(vec![]),
            ),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![(
                "a".to_string(),
                Value::Number(1.0)
            )])))
        );

        // 2. Re-entrant $done inside getter must not overwrite or prematurely interrupt conversion.
        let (outcome, _, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job(
                "reentrant_getter_done",
                r#"
                    $done({
                        get url() {
                            $done({ abort: true });
                            return "http://a.test";
                        },
                        keep: "yes",
                    });
                "#,
                Value::Object(vec![]),
            ),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![
                (
                    "url".to_string(),
                    Value::String("http://a.test".to_string())
                ),
                ("keep".to_string(), Value::String("yes".to_string())),
            ])))
        );

        // 3. Trailing infinite loop after $done still exits rapidly as Done with captured result.
        let (outcome, elapsed, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job(
                "done_then_loop",
                "$done({ ok: true }); while (true) {}",
                Value::Object(vec![]),
            ),
            Duration::from_secs(10),
        );
        assert_eq!(outcome, Outcome::Done);
        assert!(
            elapsed < Duration::from_secs(2),
            "took too long: {elapsed:?}"
        );
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![(
                "ok".to_string(),
                Value::Bool(true)
            )])))
        );

        // 4. Async $done from setTimeout works across ticks and cleans up PersistentHelpers.
        let (outcome, _, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job(
                "timer_done_value",
                "setTimeout(() => $done({ asyncOk: true, raw: new Uint8Array([4, 5, 6]) }), 5);",
                Value::Object(vec![]),
            ),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            take_result(&report),
            Some(Ok(Value::Object(vec![
                ("asyncOk".to_string(), Value::Bool(true)),
                (
                    "raw".to_string(),
                    Value::Bytes(Bytes::from_static(&[4, 5, 6]))
                ),
            ])))
        );

        // 5. OOM inside getter during $done conversion must end as OutOfMemory, never Done.
        let small_mem = Arc::new(make_executor(dir.path(), 4 * 1024 * 1024));
        let (outcome, _, report) = run_with_runner(
            small_mem,
            make_rule_job(
                "done_getter_oom",
                r#"
                    $done({
                        get boom() {
                            let a = [];
                            while (true) a.push("x".repeat(1024 * 1024));
                        }
                    });
                "#,
                Value::Object(vec![]),
            ),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::OutOfMemory);
        assert_eq!(take_result(&report), None);

        // 6. Timeout inside getter during $done conversion must end as Timeout, never Done.
        let (outcome, _, report) = run_with_runner(
            Arc::clone(&executor),
            make_rule_job(
                "done_getter_timeout",
                "$done({ get hang() { while (true) {} } });",
                Value::Object(vec![]),
            ),
            Duration::from_millis(80),
        );
        assert_eq!(outcome, Outcome::Timeout);
        assert_eq!(take_result(&report), None);

        // 7. Runner::close while blocked inside $done getter must end as Cancelled, never Done.
        {
            let runner = Runner::new(
                NonZeroUsize::new(1).unwrap(),
                executor as Arc<dyn Executor<ScriptJob>>,
                Arc::new(AtomicBool::new(true)),
            )
            .unwrap();
            let log_path = script_log_file(dir.path(), "done_getter_cancel");
            let _ = std::fs::remove_file(&log_path);
            let job = make_rule_job(
                "done_getter_cancel",
                "$done({ get hang() { console.log('ready'); while (true) {} } });",
                Value::Object(vec![]),
            );
            let report = Arc::clone(&job.report);
            let handle = runner.submit(Submission {
                name: Arc::from("done_getter_cancel"),
                kind: "rule",
                timeout: Duration::from_secs(60),
                job,
            });
            assert!(
                until(Duration::from_secs(5), || log_path.exists()),
                "getter inside $done must write probe before close()"
            );
            runner.close(Duration::from_secs(2));
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let outcome = rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), handle)
                    .await
                    .unwrap()
            });
            assert_eq!(outcome, Outcome::Cancelled);
            assert_eq!(take_result(&report), None);
        }
    }

    #[test]
    fn debug_http_script_captures_console_log_in_report_only_for_debug_http() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));
        let capture = LogCapture::start();

        let log_20_script = r#"
            for (let i = 0; i < 20; i++) {
                if (i === 3) {
                    console.log("\u4e2d".repeat(200000));
                } else if (i === 4) {
                    console.log("secret-line-S3CR3T");
                } else {
                    console.log("line-" + i);
                }
            }
            $done({});
        "#;

        // 1. debug=true http-request: 20 lines in log file, 16 lines + dropped=4 in report.log.
        let req_path = dir.path().join("dbg_http_req.js");
        std::fs::write(&req_path, log_20_script).unwrap();
        let req_job = make_job(
            "dbg_http_req",
            ScriptKind::HttpRequest(http_script_spec(false, false)),
            req_path,
            true,
            "",
            Input::HttpRequest {
                request: Value::Object(vec![("headers".to_string(), Value::Object(vec![]))]),
            },
        );
        let (outcome, _, report) =
            run_with_runner(Arc::clone(&executor), req_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        let file_text =
            std::fs::read_to_string(script_log_file(dir.path(), "dbg_http_req")).unwrap();
        assert_eq!(file_text.lines().count(), 20);
        let (lines, dropped) = report.log.lock().unwrap().take();
        assert_eq!(lines.len(), REPORT_LOG_LINES);
        assert_eq!(dropped, 4);
        assert_eq!(lines[0], "line-0");
        assert!(lines[3].ends_with(CUT));
        let prefix = lines[3].strip_suffix(CUT).unwrap();
        assert!(prefix.len() <= RECORD_MAX);
        assert_eq!(prefix.len(), 524_286);
        assert!(prefix.chars().all(|c| c == '\u{4E2D}'));
        assert_eq!(lines[4], "secret-line-S3CR3T");

        // 2. debug=true http-response: same capture behavior.
        let resp_path = dir.path().join("dbg_http_resp.js");
        std::fs::write(&resp_path, log_20_script).unwrap();
        let resp_job = make_job(
            "dbg_http_resp",
            ScriptKind::HttpResponse(http_script_spec(false, false)),
            resp_path,
            true,
            "",
            Input::HttpResponse {
                request: Value::Object(vec![("headers".to_string(), Value::Object(vec![]))]),
                response: Value::Object(vec![("headers".to_string(), Value::Object(vec![]))]),
            },
        );
        let (outcome, _, report) =
            run_with_runner(Arc::clone(&executor), resp_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        let file_text =
            std::fs::read_to_string(script_log_file(dir.path(), "dbg_http_resp")).unwrap();
        assert_eq!(file_text.lines().count(), 20);
        let (lines, dropped) = report.log.lock().unwrap().take();
        assert_eq!(lines.len(), REPORT_LOG_LINES);
        assert_eq!(dropped, 4);
        assert!(lines[3].ends_with(CUT));

        // 3. debug=false http-request: log file gets lines, report.log stays empty.
        let nodbg_job = make_job(
            "nodbg_http_req",
            ScriptKind::HttpRequest(http_script_spec(false, false)),
            PathBuf::from("nodbg_http_req.js"),
            false,
            "console.log('hidden'); $done({});",
            Input::HttpRequest {
                request: Value::Object(vec![("headers".to_string(), Value::Object(vec![]))]),
            },
        );
        let (outcome, _, report) =
            run_with_runner(Arc::clone(&executor), nodbg_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        let (lines, dropped) = report.log.lock().unwrap().take();
        assert!(lines.is_empty());
        assert_eq!(dropped, 0);

        // 4. debug=true rule / dns / cron: report.log stays empty.
        let cron_spec = rurge_config::cron::parse("* * * * *").unwrap();
        for (name, kind, input) in [
            (
                "dbg_rule",
                ScriptKind::Rule,
                Input::Rule {
                    request: Value::Object(vec![]),
                },
            ),
            (
                "dbg_dns",
                ScriptKind::Dns,
                Input::Dns {
                    domain: "example.test".to_string(),
                },
            ),
            (
                "dbg_cron",
                ScriptKind::Cron(cron_spec),
                Input::Cron {
                    cronexp: "* * * * *".to_string(),
                },
            ),
        ] {
            let path = dir.path().join(format!("{name}.js"));
            std::fs::write(&path, "console.log('non-http-debug'); $done({});").unwrap();
            let job = make_job(name, kind, path, true, "", input);
            let (outcome, _, report) =
                run_with_runner(Arc::clone(&executor), job, Duration::from_secs(5));
            assert_eq!(outcome, Outcome::Done, "{name}");
            let (lines, dropped) = report.log.lock().unwrap().take();
            assert!(lines.is_empty(), "{name}: report.log must stay empty");
            assert_eq!(dropped, 0, "{name}");
        }

        // Engine tracing logs must never leak console.log S3CR3T text.
        let tracing_lines = capture.lines();
        assert!(
            !tracing_lines.iter().any(|l| l.contains("S3CR3T")),
            "rurge tracing logs leaked console.log secret: {tracing_lines:?}"
        );
    }
}
