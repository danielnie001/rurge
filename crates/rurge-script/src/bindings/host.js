(function (host, latin1, wrapHeaders) {
    "use strict";
    const {parse, stringify} = JSON;
    const {isView} = ArrayBuffer;
    const defer = setTimeout;
    const U8 = Uint8Array;
    const bytes = value => latin1(isView(value)
        ? new U8(value.buffer, value.byteOffset, value.byteLength) : value);
    const network = parse(host.network);
    for (const value of Object.values(network)) Object.freeze(value);
    Object.defineProperty(globalThis, "$network", {value: Object.freeze(network), enumerable: true});

    const geo = (ip, field) => typeof ip === "string" ? parse(host.geo(ip))[field] : null;
    globalThis.$utils = {
        geoip: ip => geo(ip, 0),
        ipasn: ip => geo(ip, 1),
        ipaso: ip => geo(ip, 2),
        ungzip(input) {
            const raw = bytes(input);
            return raw == null ? null : host.ungzip(raw) ?? null;
        }
    };
    globalThis.$surge = {
        setSelectGroupPolicy: (name, policy) => host.select(name, policy),
        selectGroupDetails: () => parse(host.details()),
        retestGroup(name, callback) {
            if (!host.retest(name, callback)) Promise.resolve().then(() => callback({}));
        },
        setOutboundMode: mode => host.mode(mode),
        setHTTPCaptureEnabled: enabled => host.toggle("capture", enabled),
        setRewriteEnabled: enabled => host.toggle("rewrite", enabled),
        setEnhancedModeEnabled: enabled => host.toggle("enhanced", enabled),
        setCellularModeEnabled: enabled => host.toggle("cellular", enabled),
        logbook: text => host.log(String(text))
    };
    globalThis.$notification = {
        post(title, subtitle, body, options) {
            host.post(title, subtitle, body, options == null ? null : stringify(options));
        }
    };

    globalThis.$httpAPI = function (method, path, body, callback) {
        if (typeof body === "function" && callback === undefined) {
            callback = body;
            body = null;
        }
        if (typeof callback !== "function") throw new TypeError("$httpAPI requires a callback");
        const fail = error => Promise.resolve().then(() => callback({error}));
        let json;
        try {
            json = stringify(body ?? {});
        } catch {
            fail("invalid API request");
            return;
        }
        if (typeof method !== "string" || typeof path !== "string" || typeof json !== "string") {
            fail("invalid API request");
        } else if (!host.api(method, path, json, callback)) {
            fail("too many API requests");
        }
    };

    function request(method, options, redirect, callback) {
        const o = typeof options === "string" ? {url: options} : options;
        const headers = o.headers == null ? null :
            (Array.isArray(o.headers) ? o.headers : Object.entries(o.headers)).map(pair =>
                Array.isArray(pair) ? [String(pair[0]), String(pair[1])] : [String(pair.field), String(pair.value)]);
        let body = o.body, kind = "text";
        if (body != null && typeof body !== "string") {
            const raw = bytes(body);
            if (raw != null) {
                kind = "bytes";
                body = raw;
            } else if (redirect != null) {
                body = String(body);
            } else {
                kind = "json";
                body = stringify(body);
            }
        }
        const full = !!o["full-header-mode"];
        const started = host.request({
            url: String(o.url ?? ""), method, headers, body, kind, redirect,
            timeout: o.timeout, policy: o.policy, descriptor: o["policy-descriptor"],
            insecure: !!o.insecure, autoRedirect: o["auto-redirect"] !== false,
            autoCookie: o["auto-cookie"] !== false, binary: !!o["binary-mode"], full
        }, (error, response, data) => {
            if (response && redirect == null && !full) {
                response.headers = wrapHeaders(response.headers);
                if (Object.hasOwn(response, "trailers")) response.trailers = wrapHeaders(response.trailers);
            }
            callback(error, response, data);
        });
        return started;
    }

    const client = {};
    for (const method of ["GET", "POST", "PUT", "DELETE", "HEAD", "OPTIONS", "PATCH"]) {
        client[method.toLowerCase()] = (options, callback) => {
            if (typeof callback !== "function") throw new TypeError("callback required");
            let started;
            try {
                started = request(method, options, null, callback);
            } catch {
                // Never include arbitrary getters' errors or request contents.
                defer(callback, 0, "invalid request options", null, null);
                return;
            }
            if (!started) defer(callback, 0, "too many concurrent $httpClient requests", null, null);
        };
    }
    globalThis.$httpClient = client;

    function fetchResponse({status, ok, headers}, data) {
        const values = new Map();
        for (const [name, value] of headers) {
            const key = name.toLowerCase();
            values.set(key, values.has(key) ? values.get(key) + ", " + value : value);
        }
        let used = false;
        function read() {
            if (used) throw new TypeError("body already consumed");
            used = true;
            return data;
        }
        return {
            status, ok,
            headers: {
                get: key => values.get(String(key).toLowerCase()) ?? null,
                has: key => values.has(String(key).toLowerCase()),
                entries: () => values.entries(),
                [Symbol.iterator]: () => values.entries()
            },
            get bodyUsed() { return used; },
            async bytes() { return read(); },
            async arrayBuffer() { return read().buffer; },
            async text() { return new TextDecoder("utf-8", {ignoreBOM:true}).decode(read()); },
            async json() { return host.json(latin1(read())); }
        };
    }
    globalThis.fetch = (url, init = {}) => new Promise((resolve, reject) => {
        const {method = "GET", headers, body, timeout, redirect = "follow"} = init;
        if (!["follow", "manual", "error"].includes(redirect)) throw new TypeError("invalid redirect mode");
        const started = request(String(method).toUpperCase(), {url: String(url), headers, body, timeout}, redirect, (error, meta, data) => {
            if (error) reject(new TypeError(error));
            else resolve(fetchResponse(meta, data));
        });
        if (!started) reject(new TypeError("too many concurrent $httpClient requests"));
    });
})
