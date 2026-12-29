// SPDX-License-Identifier: MPL-2.0
// Object instances stay in the guest. Weak references stored in Squirrel
// arrays/tables resolve to the instance (or null) when read.
local serial = 0;
local watches = {};
local events = [];
local function send(event) {
    if (events.len() >= 4096) throw "Squirrel notification limit";
    events.append(event);
}
::Object <- class {
    _waitKey = null;
    _delegate = null;
    constructor(target = null) {
        _waitKey = ++serial;
        _delegate = target;
    }
    function _cloned(original) { _waitKey = ++serial; }
    function setDelegate(target = null) { _delegate = target; }
    function getDelegate() { return _delegate; }
    function notify() { send({key = _waitKey, all = false}); }
    function notifyAll() { send({key = _waitKey, all = true}); }
}
function notify(trigger) {
    if (typeof trigger != "string") throw "expected trigger name";
    send(trigger);
}
function wait(...) {
    if (vargv.len() > 64) throw "wait operand limit";
    local args = [];
    local refs = {};
    for (local i = 0; i < vargv.len(); ++i) {
        local v = vargv[i];
        if (v instanceof ::Object) {
            local k = v._waitKey;
            if (k == null) throw "Object constructor required";
            watches[k] <- v.weakref();
            refs[k] <- v.weakref();
            vargv[i] = null;
            args.append({__krkr_object = k});
        } else if (typeof v == "integer" || typeof v == "float" || typeof v == "string" ||
                   (typeof v == "table" && "__krkr_thread" in v)) {
            args.append(v);
        }
        v = null;
    }
    local wake = suspend({__krkr_wait = args});
    if (typeof wake == "table") {
        if ("__krkr_object" in wake && wake.__krkr_object in refs)
            return refs[wake.__krkr_object];
        if ("__krkr_thread" in wake) {
            foreach (v in vargv) {
                if (typeof v=="table" && "__krkr_thread" in v && v.__krkr_thread==wake.__krkr_thread)
                    return v;
            }
        }
    }
    return wake;
}
// Only the owner retains this closure. Rebuild the weak set to drop canceled
// waits and report destruction even if no explicit notification was queued.
return function(active) {
    local next = {};
    local dead = [];
    foreach (k in active) {
        if (!(k in watches) || watches[k] == null) dead.append(k);
        else next[k] <- watches[k].weakref();
    }
    watches = next;
    local pending = events;
    events = [];
    return [pending, dead];
}
