(function (native, latin1) {
    "use strict";
    const U8 = Uint8Array;
    const isView = ArrayBuffer.isView;
    function bytes(input) {
        const raw = latin1(isView(input) ? new U8(input.buffer, input.byteOffset, input.byteLength) : input);
        if (raw == null) throw new TypeError("expected a buffer or view");
        return raw;
    }

    globalThis.atob = s => native.atob(String(s));
    globalThis.btoa = s => native.btoa(String(s));
    globalThis.TextEncoder = class TextEncoder {
        get encoding() { return "utf-8"; }
        encode(input = "") { return native.encode(String(input).toWellFormed()); }
    };
    globalThis.TextDecoder = class TextDecoder {
        #decode;
        constructor(label = "utf-8", options = {}) {
            this.fatal = !!options.fatal;
            this.ignoreBOM = !!options.ignoreBOM;
            this.#decode = native.decoder(String(label), this.fatal, this.ignoreBOM);
        }
        get encoding() { return "utf-8"; }
        decode(input = new U8()) { return this.#decode(bytes(input)); }
    };

    const tables = new WeakMap();
    function edit(params, op, name, value) {
        const t = tables.get(params);
        t.pairs = native.editQuery(t.pairs, op, name, value);
        t.update();
    }
    class URLSearchParams {
        constructor(init = "") {
            const pairs = typeof init === "string" ? native.query(init) :
                Array.from(init[Symbol.iterator] ? init : Object.entries(init), pair => {
                    const entry = Array.from(pair, String);
                    if (entry.length !== 2) throw new TypeError("expected name and value");
                    return entry;
                });
            tables.set(this, {pairs, update() {}});
        }
        get size() { return tables.get(this).pairs.length; }
        append(k, v) {
            const t = tables.get(this);
            t.pairs.push([String(k), String(v)]);
            t.update();
        }
        delete(k, v) {
            edit(this, "delete", String(k), v === undefined ? null : String(v));
        }
        get(k) { return this.getAll(k)[0] ?? null; }
        getAll(k) { return tables.get(this).pairs.filter(([a]) => a === String(k)).map(([, b]) => b); }
        has(k, v) { return v === undefined ? this.get(k) !== null : this.getAll(k).includes(String(v)); }
        set(k, v) { edit(this, "set", String(k), String(v)); }
        sort() { edit(this, "sort", "", null); }
        *entries() {
            const table = tables.get(this);
            for (let i = 0; i < table.pairs.length; i++) yield [...table.pairs[i]];
        }
        *keys() { for (const [k] of this) yield k; }
        *values() { for (const [, v] of this) yield v; }
        [Symbol.iterator]() { return this.entries(); }
        forEach(fn, self) { for (const [k, v] of this) fn.call(self, v, k, this); }
        toString() { return native.form(tables.get(this).pairs); }
    }
    const urls = new WeakMap();
    const parse = (url, base, key = "", value = "") => JSON.parse(native.url(String(url),
        base === undefined ? null : String(base), key, String(value)));
    class URL {
        constructor(input, base) {
            const state = {parts: parse(input, base)};
            const params = new URLSearchParams(state.parts.search);
            state.params = params;
            tables.get(params).update = () => {
                state.parts = parse(state.parts.href, undefined, "search", params);
            };
            urls.set(this, state);
        }
        get searchParams() { return urls.get(this).params; }
        toString() { return this.href; }
        toJSON() { return this.href; }
    }
    for (const key of ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"]) {
        Object.defineProperty(URL.prototype, key, {
            enumerable: true, configurable: true,
            get() { return urls.get(this).parts[key]; },
            set: key === "origin" ? undefined : function (value) {
                const state = urls.get(this);
                state.parts = key === "href" ? parse(value) : parse(state.parts.href, undefined, key, value);
                if (key === "href" || key === "search") tables.get(state.params).pairs = native.query(state.parts.search);
            }
        });
    }
    globalThis.URL = URL;
    globalThis.URLSearchParams = URLSearchParams;

    const keys = new WeakMap();
    const name = alg => String(typeof alg === "string" ? alg : alg.name).toUpperCase();
    const error = (name, message) => Object.assign(new Error(message), {name});
    function operation(alg, key, usage) {
        const entry = keys.get(key);
        if (!entry || entry.name !== name(alg) || !entry.usages.includes(usage))
            throw error("InvalidAccessError", "key does not allow this operation");
        return entry.call;
    }
    function aes(alg, key, usage, input) {
        const run = operation(alg, key, usage);
        const aad = alg.additionalData === undefined ? "" : bytes(alg.additionalData);
        return run(usage === "encrypt", bytes(alg.iv), aad, bytes(input), alg.tagLength).buffer;
    }
    globalThis.crypto = {
        getRandomValues(view) {
            if (!isView(view) || !/^(?:(?:Int|Uint)(?:8|16|32)|Uint8Clamped|BigUint64|BigInt64)Array$/.test(view.constructor.name))
                throw error("TypeMismatchError", "expected an integer array");
            new U8(view.buffer, view.byteOffset, view.byteLength).set(native.random(view.byteLength));
            return view;
        },
        subtle: {
            async digest(alg, input) { return native.digest(name(alg), bytes(input)).buffer; },
            async importKey(format, input, alg, extractable, usages) {
                const type = name(alg);
                if (format !== "raw" || !["HMAC", "AES-GCM"].includes(type))
                    throw error("NotSupportedError", "unsupported key format or algorithm");
                const raw = bytes(input);
                const valid = type === "HMAC" ? ["sign", "verify"] : ["encrypt", "decrypt"];
                const allowed = Object.freeze(Array.from(usages, String));
                if (!allowed.length || allowed.some(u => !valid.includes(u))) throw new SyntaxError("invalid key usages");
                if (!raw.length) throw error("DataError", "empty key");
                const algorithm = {name: type, length: raw.length * 8};
                if (type === "HMAC") algorithm.hash = {name: name(alg.hash)};
                const call = type === "HMAC" ? native.hmac(algorithm.hash.name, raw) : native.aes(raw);
                const key = Object.freeze({type: "secret", extractable: !!extractable, algorithm, usages: allowed});
                keys.set(key, {name: type, usages: allowed, call});
                return key;
            },
            async sign(alg, key, input) { return operation(alg, key, "sign")(bytes(input), null).buffer; },
            async verify(alg, key, signature, input) { return operation(alg, key, "verify")(bytes(input), bytes(signature)); },
            async encrypt(alg, key, input) { return aes(alg, key, "encrypt", input); },
            async decrypt(alg, key, input) { return aes(alg, key, "decrypt", input); }
        }
    };
})
