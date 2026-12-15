//! What the tests of `policy-descriptor` read: the fixed sentences of design
//! 7.4, as one place, so a test says a sentence once (`the phase 5 / M4a
//! plan's M1` – `M4`).
use rurge_script::host::HttpError;

pub(crate) fn m1() -> HttpError {
    HttpError::Policy("external policies are not allowed in policy-descriptor".to_string())
}

pub(crate) fn m2() -> HttpError {
    HttpError::Policy("wireguard policies are not allowed in policy-descriptor".to_string())
}

pub(crate) fn m3() -> HttpError {
    HttpError::Policy(
        "downloaded scripts may not reference profile policies or keystore items in policy-descriptor"
            .to_string(),
    )
}

pub(crate) fn m4() -> HttpError {
    HttpError::Policy("invalid policy-descriptor".to_string())
}

pub(crate) fn m5() -> HttpError {
    HttpError::Policy("unknown policy".to_string())
}
