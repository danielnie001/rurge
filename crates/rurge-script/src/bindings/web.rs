//! Private entry points for the per-context WebAPI classes in web.js.

use crate::value::{decode_latin1, encode_latin1};
use crate::webapi::{
    WebApiError, base64,
    crypto::{self, AesGcmKey, HashAlgorithm, HmacKey},
    encoding::{TextDecoder, TextDecoderOptions, TextEncoder},
    url::{ParsedUrl, UrlSearchParams},
};
use rquickjs::{Ctx, Error, Exception, Function, Object, Result, TypedArray, function::Func};

pub(super) fn bytes(ctx: &Ctx<'_>, text: &str) -> Result<Vec<u8>> {
    decode_latin1(text).ok_or_else(|| Exception::throw_type(ctx, "invalid byte string"))
}

fn throw(ctx: &Ctx<'_>, error: WebApiError) -> Error {
    let message = error.to_string();
    let name = match error {
        WebApiError::Range(_) => return Exception::throw_range(ctx, &message),
        WebApiError::Type(_) => return Exception::throw_type(ctx, &message),
        WebApiError::InvalidCharacter => "InvalidCharacterError",
        WebApiError::QuotaExceeded => "QuotaExceededError",
        WebApiError::NotSupported(_) => "NotSupportedError",
        WebApiError::Data(_) => "DataError",
        _ => "OperationError",
    };
    let (Ok(err) | Err(err)) = Exception::from_message(ctx.clone(), &message).and_then(|ex| {
        ex.as_object().set("name", name)?;
        Ok(ex.throw())
    });
    err
}

pub(super) fn install<'js>(native: &Object<'js>) -> Result<()> {
    native.set(
        "btoa",
        Func::from(|ctx: Ctx, text: String| base64::btoa_str(&text).map_err(|e| throw(&ctx, e))),
    )?;
    native.set(
        "atob",
        Func::from(|ctx: Ctx, text: String| {
            base64::atob(&text)
                .map(|raw| encode_latin1(&raw))
                .map_err(|e| throw(&ctx, e))
        }),
    )?;
    native.set(
        "encode",
        Func::from(|ctx: Ctx<'js>, text: String| {
            TypedArray::<u8>::new_copy(ctx, TextEncoder.encode(&text))
        }),
    )?;
    native.set(
        "decoder",
        Func::from(
            |ctx: Ctx<'js>, label: String, fatal: bool, ignore_bom: bool| {
                let decoder =
                    TextDecoder::new(Some(&label), TextDecoderOptions { fatal, ignore_bom })
                        .map_err(|e| throw(&ctx, e))?;
                Function::new(ctx, move |ctx: Ctx, data: String| {
                    decoder
                        .decode(&bytes(&ctx, &data)?)
                        .map_err(|e| throw(&ctx, e))
                })
            },
        ),
    )?;
    native.set("url", Func::from(url))?;
    native.set(
        "query",
        Func::from(|query: String| pairs(&UrlSearchParams::from_query(&query))),
    )?;
    native.set(
        "editQuery",
        Func::from(
            |entries: Vec<Vec<String>>, op: String, name: String, value: Option<String>| {
                let mut params = params_from_pairs(entries);
                match op.as_str() {
                    "delete" => params.delete(&name, value.as_deref()),
                    "set" => params.set(name, value.unwrap_or_default()),
                    "sort" => params.sort(),
                    _ => unreachable!("private URLSearchParams operation"),
                }
                pairs(&params)
            },
        ),
    )?;
    native.set(
        "form",
        Func::from(|entries: Vec<Vec<String>>| params_from_pairs(entries).to_string()),
    )?;
    install_crypto(native)
}

fn params_from_pairs(entries: Vec<Vec<String>>) -> UrlSearchParams {
    let mut params = UrlSearchParams::new();
    for pair in entries {
        if let Ok([name, value]) = <[String; 2]>::try_from(pair) {
            params.append(name, value);
        }
    }
    params
}

fn pairs(params: &UrlSearchParams) -> Vec<Vec<String>> {
    params
        .entries()
        .iter()
        .map(|(k, v)| vec![k.clone(), v.clone()])
        .collect()
}

fn url(
    ctx: Ctx,
    input: String,
    base: Option<String>,
    property: String,
    value: String,
) -> Result<String> {
    let mut u = ParsedUrl::parse(&input, base.as_deref()).map_err(|e| throw(&ctx, e))?;
    match property.as_str() {
        "pathname" => u.set_pathname(&value),
        "search" => u.set_search(&value),
        "hash" => u.set_hash(&value),
        "username" => u.set_username(&value).map_err(|e| throw(&ctx, e))?,
        "password" => u.set_password(Some(&value)).map_err(|e| throw(&ctx, e))?,
        "host" => u.set_host(&value).map_err(|e| throw(&ctx, e))?,
        "protocol" => u.set_protocol(&value).map_err(|e| throw(&ctx, e))?,
        "hostname" => u.set_hostname(&value).map_err(|e| throw(&ctx, e))?,
        "port" => {
            let port = if value.is_empty() {
                None
            } else {
                Some(
                    value
                        .parse()
                        .map_err(|_| Exception::throw_type(&ctx, "invalid port"))?,
                )
            };
            u.set_port(port).map_err(|e| throw(&ctx, e))?;
        }
        _ => {}
    }
    Ok(serde_json::json!({
        "href": u.href(), "origin": u.origin(), "protocol": u.protocol(),
        "username": u.username(), "password": u.password(), "host": u.host(),
        "hostname": u.hostname(), "port": u.port(), "pathname": u.pathname(),
        "search": u.search(), "hash": u.hash(),
    })
    .to_string())
}

fn install_crypto<'js>(native: &Object<'js>) -> Result<()> {
    native.set(
        "random",
        Func::from(|ctx: Ctx<'js>, size: usize| {
            if size > crypto::RANDOM_MAX_BYTES {
                return Err(throw(&ctx, WebApiError::QuotaExceeded));
            }
            let mut data = vec![0; size];
            crypto::get_random_values(&mut data).map_err(|e| throw(&ctx, e))?;
            TypedArray::<u8>::new_copy(ctx, data)
        }),
    )?;
    native.set(
        "digest",
        Func::from(|ctx: Ctx<'js>, hash: String, data: String| {
            let alg = HashAlgorithm::parse(&hash).map_err(|e| throw(&ctx, e))?;
            let raw = bytes(&ctx, &data)?;
            TypedArray::<u8>::new_copy(ctx, crypto::digest(alg, &raw))
        }),
    )?;
    // Imported keys live only in these closures, reclaimed with the JS key.
    native.set(
        "hmac",
        Func::from(|ctx: Ctx<'js>, hash: String, raw: String| {
            let alg = HashAlgorithm::parse(&hash).map_err(|e| throw(&ctx, e))?;
            let key = HmacKey::import_raw(alg, &bytes(&ctx, &raw)?);
            Function::new(
                ctx,
                move |ctx: Ctx<'js>, data: String, sig: Option<String>| -> Result<_> {
                    let raw = bytes(&ctx, &data)?;
                    if let Some(sig) = sig {
                        let valid = key.verify(&bytes(&ctx, &sig)?, &raw);
                        Ok(rquickjs::Value::new_bool(ctx, valid))
                    } else {
                        Ok(TypedArray::<u8>::new_copy(ctx, key.sign(&raw))?.into_value())
                    }
                },
            )
        }),
    )?;
    native.set(
        "aes",
        Func::from(|ctx: Ctx<'js>, raw: String| {
            let key = AesGcmKey::import_raw(&bytes(&ctx, &raw)?).map_err(|e| throw(&ctx, e))?;
            Function::new(
                ctx,
                move |ctx: Ctx<'js>,
                      encrypt: bool,
                      iv: String,
                      aad: String,
                      data: String,
                      bits: Option<u32>| {
                    let iv = bytes(&ctx, &iv)?;
                    let aad = bytes(&ctx, &aad)?;
                    let raw = bytes(&ctx, &data)?;
                    let result = if encrypt {
                        key.encrypt(&iv, &aad, &raw, bits)
                    } else {
                        key.decrypt(&iv, &aad, &raw, bits)
                    };
                    let out = result.map_err(|e| throw(&ctx, e))?;
                    TypedArray::<u8>::new_copy(ctx, out)
                },
            )
        }),
    )?;
    Ok(())
}
