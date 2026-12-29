// SPDX-License-Identifier: MPL-2.0
// Install once per realm. Keep the dispatcher private and bind each proxy to
// one owner-issued ticket. No script property contains a host object handle.
(() => {
    const { get, has, ownKeys, getOwnPropertyDescriptor } = Reflect;
    const ProxyType = Proxy, Keys = Set;
    const root = globalThis;
    // The native constructor is also callable as Base.call(this, ...).
    // A receiver owns one TJS instance even with a derived JS prototype.
    const dispatchers = new WeakMap(), instances = new WeakMap();
    const lookup = name => String(name).split(".").reduce((o, k) => o[k], root.krkr);
    const requireInstance = o => {
        const d = instances.get(o);
        if (!d) throw new TypeError("not a TJS instance");
        return d;
    };
    function forward(proto, name, kind, owner) {
        if (["constructor", "__proto__", "tjsOverride", "tjsIsValid", "__js_missing"].includes(name)) return;
        const descriptor = { configurable: true, enumerable: true };
        if (kind === "method") {
            descriptor.writable = true;
            descriptor.value = function (...args) {
                const dispatch = requireInstance(this);
                return owner ? owner("invoke", name, this, ...args) : dispatch("get", name)(...args);
            };
        } else {
            descriptor.get = function () { return requireInstance(this)("get", name); };
            descriptor.set = function (v) { requireInstance(this)("set", name, v); };
        }
        Object.defineProperty(proto, name, descriptor);
    }
    function override(dispatch, receiver, key, value) {
        const fn = value === undefined ? receiver[key] : value;
        if (typeof fn !== "function") throw new TypeError("expected callback");
        dispatch("override", String(key), fn, receiver);
    }
    root.createTJSClass = function (name, ...parents) {
        if (parents.length > 64) throw new RangeError("too many TJS parents");
        const type = lookup(name);
        if (typeof type !== "function" || !dispatchers.has(type)) throw new TypeError("expected TJS class");
        function TJSObject(...args) {
            if (!this || this === root || instances.has(this)) throw new TypeError("invalid TJS receiver");
            const instance = new type(...args);
            const dispatch = dispatchers.get(instance);
            if (!dispatch) throw new TypeError("TJS constructor returned no instance");
            for (const [key, kind] of dispatch("members")) {
                if (!(key in this)) forward(this, key, kind);
            }
            dispatch("bind", this);
            instances.set(this, dispatch);
        }
        // The plug-in registers parents in reverse argument order, followed
        // by the concrete class. Never invoke property getters to enumerate.
        for (const base of [...parents.reverse().map(lookup), type]) {
            const owner = dispatchers.get(base);
            if (!owner) continue;
            for (const [key, kind] of owner("members")) {
                if (kind !== "field") forward(TJSObject.prototype, key, kind, owner);
            }
        }
        TJSObject.prototype.tjsIsValid = function () { return requireInstance(this)("valid"); };
        TJSObject.prototype.tjsOverride = function (key, value) {
            override(requireInstance(this), this, key, value);
        };
        return TJSObject;
    };
    return function wrap(dispatch, kind) {
        const target = kind === 1 ? function () {} : kind === 2 ? [] : {};
        function fixed(k) {
            const desc = getOwnPropertyDescriptor(target, k);
            return desc && !desc.configurable;
        }
        let proxy;
        proxy = new ProxyType(target, {
            apply(_, receiver, args) { return dispatch("call", receiver, ...args); },
            construct(_, args, constructor) {
                const instance = dispatch("new", null, ...args);
                if (constructor !== proxy) Object.setPrototypeOf(instance, constructor.prototype);
                return instance;
            },
            get(o, k, receiver) {
                if (typeof k === "symbol") return get(o, k, receiver);
                if (k === "tjsIsValid") return () => dispatch("valid");
                if (k === "tjsOverride") return (key, value) =>
                    override(dispatch, receiver, key, value);
                if (kind === 2 && k === "length") return dispatch("get", "count");
                if (fixed(k)) return get(o, k, receiver);
                const v = dispatch("get", k);
                return v === undefined ? get(o, k, receiver) : v;
            },
            set(o, k, v) {
                if (typeof k === "symbol") return Reflect.set(o, k, v);
                return dispatch("set", kind === 2 && k === "length" ? "count" : k, v);
            },
            deleteProperty(o, k) {
                return typeof k === "symbol" ? Reflect.deleteProperty(o, k) :
                    !fixed(k) && dispatch("delete", k);
            },
            has(o, k) { return has(o, k) || typeof k === "string" && dispatch("has", k); },
            ownKeys(o) { return [...new Keys([...ownKeys(o), ...dispatch("keys")])]; },
            getOwnPropertyDescriptor(o, k) {
                if (typeof k === "string" && !fixed(k) && dispatch("has", k))
                    return { configurable: true, enumerable: true, writable: true, value: dispatch("get", k) };
                return getOwnPropertyDescriptor(o, k);
            }
        });
        dispatchers.set(proxy, dispatch);
        return proxy;
    };
})()
