// Node.js URL模块实现
// WHATWG URL标准支持

use anyhow::Result;
use rusty_v8 as v8;
/// 设置URL API
pub fn setup_url_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global: _ = context.global(scope);
    // JIT-friendly WHATWG URL / URLSearchParams. The previous FunctionTemplate
    // constructors crossed into Rust on every `new URL()`, which was ~20x slower
    // than Node on the 20k URL microbench.
    let url_js = r#"
    (function() {
        function parseQuery(qs) {
            var out = [];
            if (qs == null || qs === '') return out;
            var s = String(qs);
            if (s.charCodeAt(0) === 63) s = s.slice(1);
            if (!s) return out;
            var parts = s.split('&');
            for (var i = 0; i < parts.length; i++) {
                var p = parts[i];
                if (!p) continue;
                var eq = p.indexOf('=');
                if (eq === -1) out.push([p, '']);
                else out.push([p.slice(0, eq), p.slice(eq + 1)]);
            }
            return out;
        }
        function URLSearchParams(init) {
            if (!(this instanceof URLSearchParams)) return new URLSearchParams(init);
            this._list = [];
            if (init == null || init === '') return;
            if (typeof init === 'string') this._list = parseQuery(init);
            else if (Array.isArray(init)) {
                for (var i = 0; i < init.length; i++) {
                    this._list.push([String(init[i][0]), String(init[i][1])]);
                }
            } else if (typeof init === 'object') {
                var keys = Object.keys(init);
                for (var k = 0; k < keys.length; k++) {
                    this._list.push([keys[k], String(init[keys[k]])]);
                }
            }
        }
        URLSearchParams.prototype.get = function(name) {
            name = String(name);
            var list = this._list;
            for (var i = 0; i < list.length; i++) {
                if (list[i][0] === name) return list[i][1];
            }
            return null;
        };
        URLSearchParams.prototype.set = function(name, value) {
            name = String(name);
            value = String(value);
            var list = this._list;
            var found = false;
            var next = [];
            for (var i = 0; i < list.length; i++) {
                if (list[i][0] === name) {
                    if (!found) { next.push([name, value]); found = true; }
                } else next.push(list[i]);
            }
            if (!found) next.push([name, value]);
            this._list = next;
        };
        URLSearchParams.prototype.append = function(name, value) {
            this._list.push([String(name), String(value)]);
        };
        URLSearchParams.prototype.delete = function(name) {
            name = String(name);
            var list = this._list;
            var next = [];
            for (var i = 0; i < list.length; i++) {
                if (list[i][0] !== name) next.push(list[i]);
            }
            this._list = next;
        };
        URLSearchParams.prototype.has = function(name) {
            return this.get(name) !== null;
        };
        URLSearchParams.prototype.toString = function() {
            var list = this._list;
            var s = '';
            for (var i = 0; i < list.length; i++) {
                if (i) s += '&';
                s += list[i][0] + '=' + list[i][1];
            }
            return s;
        };
        URLSearchParams.prototype.forEach = function(cb, thisArg) {
            var list = this._list;
            for (var i = 0; i < list.length; i++) cb.call(thisArg, list[i][1], list[i][0], this);
        };
        function parseAbs(input, base) {
            input = String(input);
            if (base && !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(input)) {
                var b = parseAbs(String(base), null);
                if (input.charCodeAt(0) === 47) input = b.origin + input;
                else if (input.charCodeAt(0) === 63) input = b.origin + b.pathname + input;
                else if (input.charCodeAt(0) === 35) input = b.origin + b.pathname + b.search + input;
                else {
                    var slash = b.pathname.lastIndexOf('/');
                    input = b.origin + b.pathname.slice(0, slash + 1) + input;
                }
            }
            var schemeEnd = input.indexOf('://');
            if (schemeEnd <= 0) throw new TypeError('Invalid URL');
            var protocol = input.slice(0, schemeEnd + 1);
            var rest = input.slice(schemeEnd + 3);
            var hash = '';
            var hashIdx = rest.indexOf('#');
            if (hashIdx >= 0) { hash = rest.slice(hashIdx); rest = rest.slice(0, hashIdx); }
            var search = '';
            var qIdx = rest.indexOf('?');
            if (qIdx >= 0) { search = rest.slice(qIdx); rest = rest.slice(0, qIdx); }
            var pathname = '/';
            var slashIdx = rest.indexOf('/');
            var hostport = rest;
            if (slashIdx >= 0) {
                hostport = rest.slice(0, slashIdx);
                pathname = rest.slice(slashIdx);
            }
            var hostname = hostport;
            var port = '';
            if (hostport.charCodeAt(0) === 91) {
                var end = hostport.indexOf(']');
                hostname = hostport.slice(0, end + 1);
                if (hostport.charCodeAt(end + 1) === 58) port = hostport.slice(end + 2);
            } else {
                var c = hostport.lastIndexOf(':');
                if (c >= 0) { hostname = hostport.slice(0, c); port = hostport.slice(c + 1); }
            }
            var host = port ? (hostname + ':' + port) : hostname;
            var origin = protocol + '//' + host;
            return {
                href: origin + pathname + search + hash,
                protocol: protocol,
                hostname: hostname,
                port: port,
                host: host,
                pathname: pathname,
                search: search,
                hash: hash,
                origin: origin,
                username: '',
                password: ''
            };
        }
        function URL(input, base) {
            if (!(this instanceof URL)) return new URL(input, base);
            var p = parseAbs(input, base);
            this.href = p.href;
            this.protocol = p.protocol;
            this.hostname = p.hostname;
            this.port = p.port;
            this.host = p.host;
            this.pathname = p.pathname;
            this.search = p.search;
            this.hash = p.hash;
            this.origin = p.origin;
            this.username = '';
            this.password = '';
            this.searchParams = new URLSearchParams(p.search);
        }
        URL.prototype.toString = function() { return this.href; };
        URL.prototype.toJSON = function() { return this.href; };
        URL.canParse = function(input, base) {
            try { parseAbs(input, base); return true; } catch (e) { return false; }
        };
        globalThis.URL = URL;
        globalThis.URLSearchParams = URLSearchParams;
    })();
    "#;
    if let Some(code) = v8::String::new(scope, url_js) {
        if let Some(script) = v8::Script::compile(scope, code, None) {
            let _ = script.run(scope);
        }
    }
    // url对象
    let url_obj: _ = v8::Object::new(scope);
    // url.parse
    let parse_func: _ = v8::FunctionTemplate::new(scope, url_parse_callback);
    let parse_instance: _ = parse_func.get_function(scope).unwrap();
    let parse_key: _ = v8::String::new(scope, "parse").unwrap();
    url_obj.set(scope, parse_key.into(), parse_instance.into());
    // url.format
    let format_func: _ = v8::FunctionTemplate::new(scope, url_format_callback);
    let format_instance: _ = format_func.get_function(scope).unwrap();
    let format_key: _ = v8::String::new(scope, "format").unwrap();
    url_obj.set(scope, format_key.into(), format_instance.into());
    // url.resolve
    let resolve_func: _ = v8::FunctionTemplate::new(scope, url_resolve_callback);
    let resolve_instance: _ = resolve_func.get_function(scope).unwrap();
    let resolve_key: _ = v8::String::new(scope, "resolve").unwrap();
    url_obj.set(scope, resolve_key.into(), resolve_instance.into());
    let url_module_key: _ = v8::String::new(scope, "url").unwrap();
    global.set(scope, url_module_key.into(), url_obj.into());
    Ok(())
}
#[allow(dead_code)]
fn url_constructor_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let input: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let base: _ = args
        .get(1)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let url_obj: _ = v8::Object::new(scope);
    // 解析URL
    let parsed_url: _ = parse_url_string(&input, &base);
    // 设置URL属性
    if let Some(parts) = parsed_url {
        let key_href: _ = v8::String::new(scope, "href").unwrap();
        let val_href: _ = v8::String::new(scope, &parts.href).unwrap();
        url_obj.set(scope, key_href.into(), val_href.into());
        let key_protocol: _ = v8::String::new(scope, "protocol").unwrap();
        let val_protocol: _ = v8::String::new(scope, &parts.protocol).unwrap();
        url_obj.set(scope, key_protocol.into(), val_protocol.into());
        let key_hostname: _ = v8::String::new(scope, "hostname").unwrap();
        let val_hostname: _ = v8::String::new(scope, &parts.hostname).unwrap();
        url_obj.set(scope, key_hostname.into(), val_hostname.into());
        let key_port: _ = v8::String::new(scope, "port").unwrap();
        let val_port: _ = v8::String::new(scope, &parts.port).unwrap();
        url_obj.set(scope, key_port.into(), val_port.into());
        let key_pathname: _ = v8::String::new(scope, "pathname").unwrap();
        let val_pathname: _ = v8::String::new(scope, &parts.pathname).unwrap();
        url_obj.set(scope, key_pathname.into(), val_pathname.into());
        let key_search: _ = v8::String::new(scope, "search").unwrap();
        let val_search: _ = v8::String::new(scope, &parts.search).unwrap();
        url_obj.set(scope, key_search.into(), val_search.into());
        let key_hash: _ = v8::String::new(scope, "hash").unwrap();
        let val_hash: _ = v8::String::new(scope, &parts.hash).unwrap();
        url_obj.set(scope, key_hash.into(), val_hash.into());
        let key_host: _ = v8::String::new(scope, "host").unwrap();
        let val_host: _ = v8::String::new(scope, &parts.host).unwrap();
        url_obj.set(scope, key_host.into(), val_host.into());
    }
    // toString方法
    let to_string_func: _ = v8::FunctionTemplate::new(scope, url_to_string_callback);
    let to_string_instance: _ = to_string_func.get_function(scope).unwrap();
    let to_string_key: _ = v8::String::new(scope, "toString").unwrap();
    url_obj.set(scope, to_string_key.into(), to_string_instance.into());
    // toJSON方法
    let to_json_func: _ = v8::FunctionTemplate::new(scope, url_to_json_callback);
    let to_json_instance: _ = to_json_func.get_function(scope).unwrap();
    let to_json_key: _ = v8::String::new(scope, "toJSON").unwrap();
    url_obj.set(scope, to_json_key.into(), to_json_instance.into());
    // origin属性
    let origin_key: _ = v8::String::new(scope, "origin").unwrap();
    let origin_val: _ = v8::String::new(scope, "").unwrap();
    url_obj.set(scope, origin_key.into(), origin_val.into());
    retval.set(url_obj.into());
}
fn url_to_string_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let href_key: _ = v8::String::new(scope, "href").unwrap();
    let href: _ = this
        .get(scope, href_key.into())
        .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
        .unwrap_or_default();
    retval.set(v8::String::new(scope, &href).unwrap().into());
}
fn url_to_json_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let href_key: _ = v8::String::new(scope, "href").unwrap();
    let href: _ = this
        .get(scope, href_key.into())
        .unwrap_or(v8::String::new(scope, "").unwrap().into());
    retval.set(href);
}
#[allow(dead_code)]
fn search_params_constructor_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let init: _ = args.get(0);
    let params_obj: _ = v8::Object::new(scope);
    // get方法
    let get_func: _ = v8::FunctionTemplate::new(scope, search_params_get_callback);
    let get_instance: _ = get_func.get_function(scope).unwrap();
    let get_key: _ = v8::String::new(scope, "get").unwrap();
    params_obj.set(scope, get_key.into(), get_instance.into());
    // set方法
    let set_func: _ = v8::FunctionTemplate::new(scope, search_params_set_callback);
    let set_instance: _ = set_func.get_function(scope).unwrap();
    let set_key: _ = v8::String::new(scope, "set").unwrap();
    params_obj.set(scope, set_key.into(), set_instance.into());
    // append方法
    let append_func: _ = v8::FunctionTemplate::new(scope, search_params_append_callback);
    let append_instance: _ = append_func.get_function(scope).unwrap();
    let append_key: _ = v8::String::new(scope, "append").unwrap();
    params_obj.set(scope, append_key.into(), append_instance.into());
    // delete方法
    let delete_func: _ = v8::FunctionTemplate::new(scope, search_params_delete_callback);
    let delete_instance: _ = delete_func.get_function(scope).unwrap();
    let delete_key: _ = v8::String::new(scope, "delete").unwrap();
    params_obj.set(scope, delete_key.into(), delete_instance.into());
    // has方法
    let has_func: _ = v8::FunctionTemplate::new(scope, search_params_has_callback);
    let has_instance: _ = has_func.get_function(scope).unwrap();
    let has_key: _ = v8::String::new(scope, "has").unwrap();
    params_obj.set(scope, has_key.into(), has_instance.into());
    // keys方法
    let keys_func: _ = v8::FunctionTemplate::new(scope, search_params_keys_callback);
    let keys_instance: _ = keys_func.get_function(scope).unwrap();
    let keys_key: _ = v8::String::new(scope, "keys").unwrap();
    params_obj.set(scope, keys_key.into(), keys_instance.into());
    // values方法
    let values_func: _ = v8::FunctionTemplate::new(scope, search_params_values_callback);
    let values_instance: _ = values_func.get_function(scope).unwrap();
    let values_key: _ = v8::String::new(scope, "values").unwrap();
    params_obj.set(scope, values_key.into(), values_instance.into());
    // entries方法
    let entries_func: _ = v8::FunctionTemplate::new(scope, search_params_entries_callback);
    let entries_instance: _ = entries_func.get_function(scope).unwrap();
    let entries_key: _ = v8::String::new(scope, "entries").unwrap();
    params_obj.set(scope, entries_key.into(), entries_instance.into());
    // toString方法
    let to_string_func: _ = v8::FunctionTemplate::new(scope, search_params_to_string_callback);
    let to_string_instance: _ = to_string_func.get_function(scope).unwrap();
    let to_string_key: _ = v8::String::new(scope, "toString").unwrap();
    params_obj.set(scope, to_string_key.into(), to_string_instance.into());
    // _params存储
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = v8::Array::new(scope, 0);
    params_obj.set(scope, params_key.into(), params_array.into());
    // 初始化参数
    if init.is_string() {
        let query_string: _ = init.to_string(scope).unwrap().to_rust_string_lossy(scope);
        let pairs: _ = parse_query_string(&query_string);
        let params_array: _ = v8::Array::new(scope, pairs.len() as i32);
        for (i, (key, value)) in pairs.into_iter().enumerate() {
            let pair_array: _ = v8::Array::new(scope, 2);
            let val_0: _ = v8::String::new(scope, &key).unwrap().into();
            pair_array.set_index(scope, 0, val_0);
            let val_1: _ = v8::String::new(scope, &value).unwrap().into();
            pair_array.set_index(scope, 1, val_1);
            params_array.set_index(scope, i as u32, pair_array.into());
        }
        params_obj.set(scope, params_key.into(), params_array.into());
    }
    retval.set(params_obj.into());
}
fn search_params_get_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let name: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    let mut result: v8::Local<v8::Value> = v8::null(scope).into();
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            for i in 0..arr.length() {
                let v: _ = arr.get_index(scope, i).unwrap();
                if let Some(pair) = if v.is_array() {
                    v8::Local::<v8::Array>::try_from(v).ok()
                } else {
                    None
                } {
                    if pair.length() >= 2 {
                        let key: _ = pair.get_index(scope, 0).unwrap();
                        let value: _ = pair.get_index(scope, 1).unwrap();
                        if key.to_string(scope).unwrap().to_rust_string_lossy(scope) == name {
                            result = value;
                            break;
                        }
                    }
                }
            }
        }
    }
    retval.set(result);
}
fn search_params_set_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let name: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let value: _ = args
        .get(1)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            let mut found = false;
            for i in 0..arr.length() {
                let v: _ = arr.get_index(scope, i).unwrap();
                if let Some(pair) = if v.is_array() {
                    v8::Local::<v8::Array>::try_from(v).ok()
                } else {
                    None
                } {
                    if pair.length() >= 2 {
                        let key: _ = pair.get_index(scope, 0).unwrap();
                        if key.to_string(scope).unwrap().to_rust_string_lossy(scope) == name {
                            let new_value: _ = v8::String::new(scope, &value).unwrap().into();
                            pair.set_index(scope, 1, new_value);
                            found = true;
                            break;
                        }
                    }
                }
            }
            if !found {
                let pair_array: _ = v8::Array::new(scope, 2);
                let name_val: _ = v8::String::new(scope, &name).unwrap().into();
                pair_array.set_index(scope, 0, name_val);
                let value_val: _ = v8::String::new(scope, &value).unwrap().into();
                pair_array.set_index(scope, 1, value_val);
                let length: _ = arr.length();
                arr.set_index(scope, length, pair_array.into());
            }
        }
    }
    retval.set(this.into());
}
fn search_params_append_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let name: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let value: _ = args
        .get(1)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            let pair_array: _ = v8::Array::new(scope, 2);
            let val_0: _ = v8::String::new(scope, &name).unwrap().into();
            pair_array.set_index(scope, 0, val_0);
            let val_1: _ = v8::String::new(scope, &value).unwrap().into();
            pair_array.set_index(scope, 1, val_1);
            let length: _ = arr.length();
            arr.set_index(scope, length, pair_array.into());
        }
    }
    retval.set(this.into());
}
fn search_params_delete_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let name: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            let new_arr = v8::Array::new(scope, 0);
            let mut new_index = 0;
            for i in 0..arr.length() {
                let v: _ = arr.get_index(scope, i).unwrap();
                if let Some(pair) = if v.is_array() {
                    v8::Local::<v8::Array>::try_from(v).ok()
                } else {
                    None
                } {
                    if pair.length() >= 2 {
                        let key: _ = pair.get_index(scope, 0).unwrap();
                        if key.to_string(scope).unwrap().to_rust_string_lossy(scope) != name {
                            new_arr.set_index(scope, new_index, pair.into());
                            new_index += 1;
                        }
                    }
                }
            }
            this.set(scope, params_key.into(), new_arr.into());
        }
    }
    retval.set(this.into());
}
fn search_params_has_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let name: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    let mut has = false;
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            for i in 0..arr.length() {
                let v: _ = arr.get_index(scope, i).unwrap();
                if let Some(pair) = if v.is_array() {
                    v8::Local::<v8::Array>::try_from(v).ok()
                } else {
                    None
                } {
                    if pair.length() >= 2 {
                        let key: _ = pair.get_index(scope, 0).unwrap();
                        if key.to_string(scope).unwrap().to_rust_string_lossy(scope) == name {
                            has = true;
                            break;
                        }
                    }
                }
            }
        }
    }
    retval.set(v8::Boolean::new(scope, has).into());
}
fn search_params_keys_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    let keys_array: _ = v8::Array::new(scope, 0);
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            let mut key_index = 0;
            let mut seen_keys = std::collections::HashSet::new();
            for i in 0..arr.length() {
                let v: _ = arr.get_index(scope, i).unwrap();
                if let Some(pair) = if v.is_array() {
                    v8::Local::<v8::Array>::try_from(v).ok()
                } else {
                    None
                } {
                    if pair.length() >= 2 {
                        let key: _ = pair.get_index(scope, 0).unwrap();
                        let key_str: _ = key.to_string(scope).unwrap().to_rust_string_lossy(scope);
                        if seen_keys.insert(key_str.clone()) {
                            let _val_0: _ = v8::String::new(scope, &key_str).unwrap();
                            keys_array.set_index(scope, key_index, _val_0.into());
                            key_index += 1;
                        }
                    }
                }
            }
        }
    }
    retval.set(keys_array.into());
}
fn search_params_values_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    let values_array: _ = v8::Array::new(scope, 0);
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            let mut value_index = 0;
            for i in 0..arr.length() {
                let v: _ = arr.get_index(scope, i).unwrap();
                if let Some(pair) = if v.is_array() {
                    v8::Local::<v8::Array>::try_from(v).ok()
                } else {
                    None
                } {
                    if pair.length() >= 2 {
                        let value: _ = pair.get_index(scope, 1).unwrap();
                        values_array.set_index(scope, value_index, value);
                        value_index += 1;
                    }
                }
            }
        }
    }
    retval.set(values_array.into());
}
fn search_params_entries_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    retval.set(params_array);
}
fn search_params_to_string_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this: _ = args.this();
    let params_key: _ = v8::String::new(scope, "_params").unwrap();
    let params_array: _ = this.get(scope, params_key.into()).unwrap();
    let mut query_string = String::new();
    if params_array.is_array() {
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(params_array) {
            for i in 0..arr.length() {
                let v: _ = arr.get_index(scope, i).unwrap();
                if let Some(pair) = if v.is_array() {
                    v8::Local::<v8::Array>::try_from(v).ok()
                } else {
                    None
                } {
                    if pair.length() >= 2 {
                        let key: _ = pair.get_index(scope, 0).unwrap();
                        let value: _ = pair.get_index(scope, 1).unwrap();
                        let key_str: _ = key.to_string(scope).unwrap().to_rust_string_lossy(scope);
                        let value_str: _ =
                            value.to_string(scope).unwrap().to_rust_string_lossy(scope);
                        if !query_string.is_empty() {
                            query_string.push('&');
                        }
                        query_string.push_str(&format!("{}={}", key_str, value_str));
                    }
                }
            }
        }
    }
    retval.set(v8::String::new(scope, &query_string).unwrap().into());
}
// 旧版URL API兼容函数
fn url_parse_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let url_str: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let parsed_url: _ = parse_url_string(&url_str, "");
    let url_obj: _ = v8::Object::new(scope);
    if let Some(parts) = parsed_url {
        let key_href: _ = v8::String::new(scope, "href").unwrap();
        let val_href: _ = v8::String::new(scope, &parts.href).unwrap();
        url_obj.set(scope, key_href.into(), val_href.into());
        let key_protocol: _ = v8::String::new(scope, "protocol").unwrap();
        let val_protocol: _ = v8::String::new(scope, &parts.protocol).unwrap();
        url_obj.set(scope, key_protocol.into(), val_protocol.into());
        let key_hostname: _ = v8::String::new(scope, "hostname").unwrap();
        let val_hostname: _ = v8::String::new(scope, &parts.hostname).unwrap();
        url_obj.set(scope, key_hostname.into(), val_hostname.into());
        let key_port: _ = v8::String::new(scope, "port").unwrap();
        let val_port: _ = v8::String::new(scope, &parts.port).unwrap();
        url_obj.set(scope, key_port.into(), val_port.into());
        let key_pathname: _ = v8::String::new(scope, "pathname").unwrap();
        let val_pathname: _ = v8::String::new(scope, &parts.pathname).unwrap();
        url_obj.set(scope, key_pathname.into(), val_pathname.into());
        let key_search: _ = v8::String::new(scope, "search").unwrap();
        let val_search: _ = v8::String::new(scope, &parts.search).unwrap();
        url_obj.set(scope, key_search.into(), val_search.into());
        let key_hash: _ = v8::String::new(scope, "hash").unwrap();
        let val_hash: _ = v8::String::new(scope, &parts.hash).unwrap();
        url_obj.set(scope, key_hash.into(), val_hash.into());
        let key_host: _ = v8::String::new(scope, "host").unwrap();
        let val_host: _ = v8::String::new(scope, &parts.host).unwrap();
        url_obj.set(scope, key_host.into(), val_host.into());
    }
    retval.set(url_obj.into());
}
fn url_format_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let url_obj: _ = args.get(0);
    let mut href = String::new();
    if let Some(obj) = url_obj.to_object(scope) {
        let protocol_key: _ = v8::String::new(scope, "protocol").unwrap();
        let protocol: _ = obj
            .get(scope, protocol_key.into())
            .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
            .unwrap_or_default();
        let hostname_key: _ = v8::String::new(scope, "hostname").unwrap();
        let hostname: _ = obj
            .get(scope, hostname_key.into())
            .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
            .unwrap_or_default();
        let pathname_key: _ = v8::String::new(scope, "pathname").unwrap();
        let pathname: _ = obj
            .get(scope, pathname_key.into())
            .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
            .unwrap_or_default();
        href = format!("{}{}{}", protocol, hostname, pathname);
    }
    retval.set(v8::String::new(scope, &href).unwrap().into());
}
fn url_resolve_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let from: _ = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let to: _ = args
        .get(1)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let result: _ = if to.starts_with('/') {
        // 绝对路径
        format!("{}{}", from, to)
    } else {
        // 相对路径
        format!("{}/{}", from.trim_end_matches('/'), to)
    };
    retval.set(v8::String::new(scope, &result).unwrap().into());
}
// 辅助数据结构
struct ParsedUrl {
    href: String,
    protocol: String,
    hostname: String,
    port: String,
    pathname: String,
    search: String,
    hash: String,
    host: String,
}
// URL解析辅助函数
fn parse_url_string(url: &str, _base: &str) -> Option<ParsedUrl> {
    // 简化的URL解析实现
    let mut parts = ParsedUrl {
        href: url.to_string(),
        protocol: "".to_string(),
        hostname: "".to_string(),
        port: "".to_string(),
        pathname: "".to_string(),
        search: "".to_string(),
        hash: "".to_string(),
        host: "".to_string(),
    };
    // 提取协议
    if let Some(colon_pos) = url.find("://") {
        parts.protocol = format!("{}:", &url[..colon_pos]);
        let remainder: _ = &url[colon_pos + 3..];
        // 提取主机和路径
        if let Some(slash_pos) = remainder.find('/') {
            let host_part: _ = &remainder[..slash_pos];
            let path_part: _ = &remainder[slash_pos..];
            parts.hostname = host_part.to_string();
            parts.host = host_part.to_string();
            parts.pathname = path_part.to_string();
        } else {
            parts.hostname = remainder.to_string();
            parts.host = remainder.to_string();
            parts.pathname = "/".to_string();
        }
    }
    Some(parts)
}
// 查询字符串解析
#[allow(dead_code)]
fn parse_query_string(query: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let parts: _ = query.split('&');
    for part in parts {
        if let Some(eq_pos) = part.find('=') {
            let key: _ = urlencoding::decode(&part[..eq_pos])
                .unwrap_or_default()
                .to_string();
            let value: _ = urlencoding::decode(&part[eq_pos + 1..])
                .unwrap_or_default()
                .to_string();
            pairs.push((key, value));
        }
    }
    pairs
}

/// Errors from the Node-shaped `fileURLToPath` / `pathToFileURL` helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileUrlError {
    InvalidArgType { message: String },
    InvalidUrl { message: String },
    InvalidUrlScheme { message: String },
    InvalidFileUrlHost { message: String },
}

impl FileUrlError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidArgType { .. } => "ERR_INVALID_ARG_TYPE",
            Self::InvalidUrl { .. } => "ERR_INVALID_URL",
            Self::InvalidUrlScheme { .. } => "ERR_INVALID_URL_SCHEME",
            Self::InvalidFileUrlHost { .. } => "ERR_INVALID_FILE_URL_HOST",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::InvalidArgType { message }
            | Self::InvalidUrl { message }
            | Self::InvalidUrlScheme { message }
            | Self::InvalidFileUrlHost { message } => message,
        }
    }
}

/// Build (or reuse) the CLI / CJS `require('url')` object: G10 `URL` /
/// `URLSearchParams`, POSIX `fileURLToPath` / `pathToFileURL`, and legacy
/// `parse` / `format` / `resolve`. Cached on `globalThis.__amber_node_url` so
/// `require('url')` and `require('node:url')` share the same function identities.
/// Legacy helpers stay Preview (outside the G26 Stable file-URL contract) but
/// must exist: packages such as node-fetch named-import `format` from `node:url`.
pub fn create_require_url_module<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> v8::Local<'s, v8::Object> {
    let global = scope.get_current_context().global(scope);
    let cache_key = v8::String::new(scope, "__amber_node_url").unwrap();
    if let Some(cached) = global.get(scope, cache_key.into()) {
        if let Ok(obj) = v8::Local::<v8::Object>::try_from(cached) {
            if !obj.is_undefined() && !obj.is_null() {
                let futp_key = v8::String::new(scope, "fileURLToPath").unwrap();
                if let Some(futp) = obj.get(scope, futp_key.into()) {
                    if futp.is_function() {
                        attach_legacy_url_helpers(scope, obj);
                        attach_url_to_http_options_helper(scope, obj);
                        return obj;
                    }
                }
            }
        }
    }

    let url_module = v8::Object::new(scope);

    for name in ["URL", "URLSearchParams"] {
        let key = v8::String::new(scope, name).unwrap();
        if let Some(value) = global.get(scope, key.into()) {
            url_module.set(scope, key.into(), value);
        }
    }

    let file_url_to_path = v8::Function::new(scope, file_url_to_path_callback).unwrap();
    let path_to_file_url = v8::Function::new(scope, path_to_file_url_callback).unwrap();
    let futp_key = v8::String::new(scope, "fileURLToPath").unwrap();
    let ptfu_key = v8::String::new(scope, "pathToFileURL").unwrap();
    url_module.set(scope, futp_key.into(), file_url_to_path.into());
    url_module.set(scope, ptfu_key.into(), path_to_file_url.into());
    attach_legacy_url_helpers(scope, url_module);
    attach_url_to_http_options_helper(scope, url_module);

    let cache_key = v8::String::new(scope, "__amber_node_url").unwrap();
    global.set(scope, cache_key.into(), url_module.into());
    url_module
}

fn attach_legacy_url_helpers(scope: &mut v8::PinScope, url_module: v8::Local<v8::Object>) {
    let parse_key = v8::String::new(scope, "parse").unwrap();
    let already = url_module
        .get(scope, parse_key.into())
        .map(|v| v.is_function())
        .unwrap_or(false);
    if already {
        return;
    }
    let parse_fn = v8::Function::new(scope, legacy_parse_callback).unwrap();
    let format_fn = v8::Function::new(scope, legacy_format_callback).unwrap();
    let resolve_fn = v8::Function::new(scope, legacy_resolve_callback).unwrap();
    let format_key = v8::String::new(scope, "format").unwrap();
    let resolve_key = v8::String::new(scope, "resolve").unwrap();
    url_module.set(scope, parse_key.into(), parse_fn.into());
    url_module.set(scope, format_key.into(), format_fn.into());
    url_module.set(scope, resolve_key.into(), resolve_fn.into());
}

fn attach_url_to_http_options_helper(scope: &mut v8::PinScope, url_module: v8::Local<v8::Object>) {
    let helper_key = v8::String::new(scope, "urlToHttpOptions").unwrap();
    if url_module
        .get(scope, helper_key.into())
        .map(|v| v.is_function())
        .unwrap_or(false)
    {
        return;
    }
    let source = v8::String::new(
        scope,
        r#"(function(url) {
            const URLCtor = globalThis.URL;
            if (!(url instanceof URLCtor)) {
                throw new TypeError('The "url" argument must be an instance of URL');
            }
            const path = url.pathname + url.search;
            return {
                protocol: url.protocol,
                hostname: url.hostname,
                hash: url.hash,
                search: url.search,
                pathname: url.pathname,
                path: path || '/',
                href: url.href,
            };
        })"#,
    )
    .unwrap();
    let script = v8::Script::compile(scope, source, None).unwrap();
    let factory = script.run(scope).unwrap();
    let factory_fn = v8::Local::<v8::Function>::try_from(factory).unwrap();
    url_module.set(scope, helper_key.into(), factory_fn.into());
}

fn throw_file_url_error(scope: &mut v8::PinScope, err: &FileUrlError) {
    let message = v8::String::new(scope, err.message()).unwrap();
    let exception = match err {
        FileUrlError::InvalidArgType { .. }
        | FileUrlError::InvalidUrlScheme { .. }
        | FileUrlError::InvalidFileUrlHost { .. } => v8::Exception::type_error(scope, message),
        FileUrlError::InvalidUrl { .. } => v8::Exception::type_error(scope, message),
    };
    if let Some(error_object) = exception.to_object(scope) {
        if let (Some(code_key), Some(code_value)) = (
            v8::String::new(scope, "code"),
            v8::String::new(scope, err.code()),
        ) {
            error_object.set(scope, code_key.into(), code_value.into());
        }
    }
    scope.throw_exception(exception);
}

fn file_url_to_path_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let input = args.get(0);
    let href = match file_url_input_href(scope, input) {
        Ok(href) => href,
        Err(err) => {
            throw_file_url_error(scope, &err);
            return;
        }
    };
    match file_url_to_path(&href) {
        Ok(path) => {
            let out = v8::String::new(scope, &path).unwrap();
            rv.set(out.into());
        }
        Err(err) => throw_file_url_error(scope, &err),
    }
}

fn path_to_file_url_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let input = args.get(0);
    if !input.is_string() {
        let received = js_type_name(scope, input);
        throw_file_url_error(
            scope,
            &FileUrlError::InvalidArgType {
                message: format!(
                    "The \"path\" argument must be of type string. Received {received}"
                ),
            },
        );
        return;
    }
    let path = input
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let href = path_to_file_url_href(&path);
    let global = scope.get_current_context().global(scope);
    let url_key = v8::String::new(scope, "URL").unwrap();
    let Some(url_ctor_val) = global.get(scope, url_key.into()) else {
        throw_file_url_error(
            scope,
            &FileUrlError::InvalidUrl {
                message: "Invalid URL".to_string(),
            },
        );
        return;
    };
    let Ok(url_ctor) = v8::Local::<v8::Function>::try_from(url_ctor_val) else {
        throw_file_url_error(
            scope,
            &FileUrlError::InvalidUrl {
                message: "Invalid URL".to_string(),
            },
        );
        return;
    };
    let href_val = v8::String::new(scope, &href).unwrap();
    if let Some(instance) = url_ctor.new_instance(scope, &[href_val.into()]) {
        rv.set(instance.into());
    } else {
        throw_file_url_error(
            scope,
            &FileUrlError::InvalidUrl {
                message: "Invalid URL".to_string(),
            },
        );
    }
}

fn file_url_input_href(
    scope: &mut v8::PinScope,
    input: v8::Local<v8::Value>,
) -> Result<String, FileUrlError> {
    if input.is_string() {
        return Ok(input
            .to_string(scope)
            .map(|s| s.to_rust_string_lossy(scope))
            .unwrap_or_default());
    }
    if let Some(obj) = input.to_object(scope) {
        let global = scope.get_current_context().global(scope);
        let url_key = v8::String::new(scope, "URL").unwrap();
        if let Some(url_ctor_val) = global.get(scope, url_key.into()) {
            if let Ok(url_ctor) = v8::Local::<v8::Object>::try_from(url_ctor_val) {
                if obj.instance_of(scope, url_ctor).unwrap_or(false) {
                    let href_key = v8::String::new(scope, "href").unwrap();
                    if let Some(href_val) = obj.get(scope, href_key.into()) {
                        if let Some(href) = href_val.to_string(scope) {
                            return Ok(href.to_rust_string_lossy(scope));
                        }
                    }
                }
            }
        }
    }
    let received = js_type_name(scope, input);
    Err(FileUrlError::InvalidArgType {
        message: format!(
            "The \"path\" argument must be of type string or an instance of URL. Received {received}"
        ),
    })
}

fn js_type_name(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> String {
    if value.is_null() {
        return "null".to_string();
    }
    if value.is_undefined() {
        return "undefined".to_string();
    }
    if value.is_string() {
        return "type string".to_string();
    }
    if value.is_number() {
        return format!(
            "type number ({})",
            value
                .to_string(scope)
                .map(|s| s.to_rust_string_lossy(scope))
                .unwrap_or_else(|| "NaN".to_string())
        );
    }
    if value.is_boolean() {
        return "type boolean".to_string();
    }
    if let Some(obj) = value.to_object(scope) {
        let ctor_key = v8::String::new(scope, "constructor").unwrap();
        if let Some(ctor) = obj.get(scope, ctor_key.into()) {
            if let Some(ctor_obj) = ctor.to_object(scope) {
                let name_key = v8::String::new(scope, "name").unwrap();
                if let Some(name_val) = ctor_obj.get(scope, name_key.into()) {
                    if let Some(name) = name_val.to_string(scope) {
                        let name = name.to_rust_string_lossy(scope);
                        if !name.is_empty() {
                            return format!("an instance of {name}");
                        }
                    }
                }
            }
        }
        return "an instance of Object".to_string();
    }
    "an unknown value".to_string()
}

/// POSIX `path.resolve`-style resolution for a single path argument.
pub fn posix_resolve_path(path: &str) -> String {
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/".to_string());
    let absolute = if path.starts_with('/') {
        path.to_string()
    } else if path.is_empty() {
        cwd
    } else {
        format!("{}/{}", cwd.trim_end_matches('/'), path)
    };
    posix_normalize_absolute(&absolute)
}

fn posix_normalize_absolute(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            segments.pop();
            continue;
        }
        segments.push(part);
    }
    if segments.is_empty() {
        return "/".to_string();
    }
    format!("/{}", segments.join("/"))
}

/// Encode a POSIX absolute path for a `file:` URL pathname (Node `pathToFileURL`).
pub fn encode_file_url_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for &byte in path.as_bytes() {
        // Match Node pathToFileURL's encode set; returned href is G10 `URL` serialization.
        let keep = matches!(
            byte,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'/'
                | b'-'
                | b'.'
                | b'_'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b':'
                | b'='
                | b'@'
        );
        if keep {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(char::from(HEX[(byte >> 4) as usize]));
            out.push(char::from(HEX[(byte & 0x0f) as usize]));
        }
    }
    out
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Node-shaped `pathToFileURL(path).href` for the POSIX host contract.
pub fn path_to_file_url_href(path: &str) -> String {
    let resolved = posix_resolve_path(path);
    format!("file://{}", encode_file_url_path(&resolved))
}

/// Node-shaped POSIX `fileURLToPath` for a `file:` href string.
pub fn file_url_to_path(input: &str) -> Result<String, FileUrlError> {
    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("file:") {
        // Distinguish unparseable junk from wrong scheme when possible.
        if !trimmed.contains(':') {
            return Err(FileUrlError::InvalidUrl {
                message: "Invalid URL".to_string(),
            });
        }
        return Err(FileUrlError::InvalidUrlScheme {
            message: "The URL must be of scheme file".to_string(),
        });
    }

    let after_scheme = &trimmed["file:".len()..];
    if !after_scheme.starts_with("//") {
        return Err(FileUrlError::InvalidUrl {
            message: "Invalid URL".to_string(),
        });
    }
    let rest = &after_scheme[2..];

    let (host, path_encoded) = if let Some(slash) = rest.find('/') {
        (&rest[..slash], &rest[slash..])
    } else if rest.is_empty() {
        ("", "/")
    } else {
        // `file://hostname` with no path — treat path as `/` after host check.
        (rest, "/")
    };

    let host_ok = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    if !host_ok {
        #[cfg(windows)]
        let platform = "windows";
        #[cfg(not(windows))]
        let platform = "linux";
        return Err(FileUrlError::InvalidFileUrlHost {
            message: format!("File URL host must be \"localhost\" or empty on {platform}"),
        });
    }

    let decoded = percent_decode_path(path_encoded)?;
    if decoded.is_empty() {
        Ok("/".to_string())
    } else {
        Ok(decoded)
    }
}

fn percent_decode_path(input: &str) -> Result<String, FileUrlError> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| FileUrlError::InvalidUrl {
        message: "Invalid URL".to_string(),
    })
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Node-shaped legacy `url.parse` fields. `None` serializes as JS `null`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyUrlParts {
    pub protocol: Option<String>,
    pub slashes: Option<bool>,
    pub auth: Option<String>,
    pub host: Option<String>,
    pub port: Option<String>,
    pub hostname: Option<String>,
    pub hash: Option<String>,
    pub search: Option<String>,
    pub query: Option<String>,
    pub pathname: Option<String>,
    pub path: Option<String>,
    pub href: String,
}

fn is_protocol_start(input: &str) -> Option<usize> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b':' {
            return Some(i);
        }
        if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'.' || b == b'-') {
            return None;
        }
        i += 1;
    }
    None
}

fn split_host_port(hostport: &str) -> (String, Option<String>, String) {
    if hostport.starts_with('[') {
        if let Some(end) = hostport.find(']') {
            let hostname = hostport[1..end].to_string();
            let rest = &hostport[end + 1..];
            let port = rest.strip_prefix(':').and_then(|p| {
                if p.is_empty() {
                    None
                } else {
                    Some(p.to_string())
                }
            });
            let host = if let Some(ref p) = port {
                format!("[{hostname}]:{p}")
            } else {
                format!("[{hostname}]")
            };
            return (hostname, port, host);
        }
    }
    if let Some(colon) = hostport.rfind(':') {
        let maybe_port = &hostport[colon + 1..];
        if !maybe_port.is_empty() && maybe_port.bytes().all(|b| b.is_ascii_digit()) {
            let hostname = hostport[..colon].to_string();
            return (
                hostname.clone(),
                Some(maybe_port.to_string()),
                hostport.to_string(),
            );
        }
    }
    (hostport.to_string(), None, hostport.to_string())
}

/// Parse a legacy Node `url.parse` string. `slashes_denote_host` matches the
/// third `url.parse` argument.
pub fn legacy_parse(input: &str, slashes_denote_host: bool) -> LegacyUrlParts {
    let mut rest = input;
    let mut hash = None;
    if let Some(idx) = rest.find('#') {
        hash = Some(rest[idx..].to_string());
        rest = &rest[..idx];
    }
    let mut search = None;
    let mut query = None;
    if let Some(idx) = rest.find('?') {
        search = Some(rest[idx..].to_string());
        query = Some(rest[idx + 1..].to_string());
        rest = &rest[..idx];
    }

    let mut protocol = None;
    let mut after_protocol = rest;
    if let Some(colon) = is_protocol_start(rest) {
        protocol = Some(rest[..=colon].to_ascii_lowercase());
        after_protocol = &rest[colon + 1..];
    }

    let mut slashes = None;
    let mut auth = None;
    let mut host = None;
    let mut hostname = None;
    let mut port = None;
    let mut pathname_src = after_protocol;

    let has_slashes = after_protocol.starts_with("//");
    let proto_name = protocol
        .as_deref()
        .map(|p| p.trim_end_matches(':'))
        .unwrap_or("");
    let slashed_protocol = matches!(
        proto_name,
        "http" | "https" | "ftp" | "gopher" | "file" | "ws" | "wss"
    );
    if has_slashes && (protocol.is_some() || slashes_denote_host || slashed_protocol) {
        slashes = Some(true);
        let authority_and_path = &after_protocol[2..];
        let slash = authority_and_path.find('/');
        let (authority, path_part) = match slash {
            Some(i) => (&authority_and_path[..i], &authority_and_path[i..]),
            None => (authority_and_path, ""),
        };
        pathname_src = path_part;
        let (auth_part, hostport) = match authority.find('@') {
            Some(i) => (Some(authority[..i].to_string()), &authority[i + 1..]),
            None => (None, authority),
        };
        auth = auth_part.filter(|a| !a.is_empty());
        let (hn, pt, h) = split_host_port(hostport);
        hostname = Some(hn);
        port = pt;
        host = Some(h);
    } else if protocol.as_deref() == Some("mailto:") {
        // Node treats `mailto:user@host` as auth + host.
        if let Some(at) = after_protocol.find('@') {
            auth = Some(after_protocol[..at].to_string());
            let host_part = &after_protocol[at + 1..];
            hostname = Some(host_part.to_string());
            host = Some(host_part.to_string());
            pathname_src = "";
        }
    }

    let pathname = if protocol.is_none() && slashes != Some(true) {
        // Relative path: leftover after stripping hash/search is the pathname.
        if rest.is_empty() {
            None
        } else {
            Some(rest.to_string())
        }
    } else if pathname_src.is_empty() {
        if host.is_some() && slashes == Some(true) {
            Some("/".to_string())
        } else {
            None
        }
    } else {
        Some(pathname_src.to_string())
    };

    let path = match (&pathname, &search) {
        (Some(p), Some(s)) => Some(format!("{p}{s}")),
        (Some(p), None) => Some(p.clone()),
        (None, Some(s)) => Some(s.clone()),
        (None, None) => None,
    };

    LegacyUrlParts {
        protocol,
        slashes,
        auth,
        host,
        port,
        hostname,
        hash,
        search,
        query,
        pathname,
        path,
        href: input.to_string(),
    }
}

fn ensure_prefix(value: &str, prefix: char) -> String {
    if value.is_empty() || value.starts_with(prefix) {
        value.to_string()
    } else {
        format!("{prefix}{value}")
    }
}

/// Format a legacy parse object (or equivalent fields) back to a URL string.
pub fn legacy_format_parts(parts: &LegacyUrlParts) -> String {
    let mut out = String::new();
    if let Some(protocol) = &parts.protocol {
        if protocol.ends_with(':') {
            out.push_str(protocol);
        } else {
            out.push_str(protocol);
            out.push(':');
        }
    }
    let emit_slashes = parts.slashes == Some(true)
        || parts
            .protocol
            .as_deref()
            .map(|p| {
                matches!(
                    p.trim_end_matches(':'),
                    "http" | "https" | "ftp" | "gopher" | "file" | "ws" | "wss"
                )
            })
            .unwrap_or(false);
    if emit_slashes {
        out.push_str("//");
    }
    if let Some(auth) = &parts.auth {
        if !auth.is_empty() {
            out.push_str(auth);
            out.push('@');
        }
    }
    if let Some(host) = &parts.host {
        out.push_str(host);
    } else if let Some(hostname) = &parts.hostname {
        out.push_str(hostname);
        if let Some(port) = &parts.port {
            if !port.is_empty() {
                out.push(':');
                out.push_str(port);
            }
        }
    }
    if let Some(pathname) = &parts.pathname {
        if emit_slashes && !pathname.is_empty() && !pathname.starts_with('/') {
            out.push('/');
        }
        out.push_str(pathname);
    } else if emit_slashes && parts.host.is_some() {
        out.push('/');
    }
    if let Some(search) = &parts.search {
        if !search.is_empty() {
            out.push_str(&ensure_prefix(search, '?'));
        }
    } else if let Some(query) = &parts.query {
        if !query.is_empty() {
            out.push('?');
            out.push_str(query);
        }
    }
    if let Some(hash) = &parts.hash {
        if !hash.is_empty() {
            out.push_str(&ensure_prefix(hash, '#'));
        }
    }
    if out.is_empty() {
        parts.href.clone()
    } else {
        out
    }
}

fn dirname_pathname(pathname: &str) -> String {
    if pathname.is_empty() || pathname == "/" {
        return "/".to_string();
    }
    match pathname.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => pathname[..=i].to_string(),
        None => String::new(),
    }
}

fn normalize_resolved_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/') && path.len() > 1;
    let mut stack: Vec<&str> = Vec::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            stack.pop();
            continue;
        }
        stack.push(part);
    }
    let mut out = if absolute {
        format!("/{}", stack.join("/"))
    } else {
        stack.join("/")
    };
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    if out.is_empty() {
        if absolute {
            "/".to_string()
        } else {
            String::new()
        }
    } else {
        out
    }
}

/// Node-shaped `url.resolve(from, to)`.
pub fn legacy_resolve(from: &str, to: &str) -> String {
    if to.is_empty() {
        return from.to_string();
    }
    let to_parsed = legacy_parse(to, true);
    if to_parsed.protocol.is_some() {
        return legacy_format_parts(&to_parsed);
    }
    if to.starts_with("//") {
        let from_parsed = legacy_parse(from, true);
        let mut combined = to_parsed;
        combined.protocol = from_parsed.protocol;
        combined.slashes = Some(true);
        combined.href = legacy_format_parts(&combined);
        return combined.href;
    }

    let mut base = legacy_parse(from, true);
    if to.starts_with('#') {
        base.hash = Some(to.to_string());
        base.href = legacy_format_parts(&base);
        return base.href;
    }
    if to.starts_with('?') {
        base.search = Some(to.to_string());
        base.query = Some(to[1..].to_string());
        base.hash = None;
        base.path = match &base.pathname {
            Some(p) => Some(format!("{p}{to}")),
            None => Some(to.to_string()),
        };
        base.href = legacy_format_parts(&base);
        return base.href;
    }

    let (to_path, to_search, to_hash) = {
        let mut rest = to;
        let mut hash = None;
        if let Some(i) = rest.find('#') {
            hash = Some(rest[i..].to_string());
            rest = &rest[..i];
        }
        let mut search = None;
        if let Some(i) = rest.find('?') {
            search = Some(rest[i..].to_string());
            rest = &rest[..i];
        }
        (rest.to_string(), search, hash)
    };

    if to_path.starts_with('/') {
        base.pathname = Some(normalize_resolved_path(&to_path));
    } else {
        let dir = dirname_pathname(base.pathname.as_deref().unwrap_or("/"));
        let joined = format!("{dir}{to_path}");
        base.pathname = Some(normalize_resolved_path(&joined));
    }
    base.search = to_search.clone();
    base.query = to_search.as_ref().map(|s| s[1..].to_string());
    base.hash = to_hash;
    base.path = match (&base.pathname, &base.search) {
        (Some(p), Some(s)) => Some(format!("{p}{s}")),
        (Some(p), None) => Some(p.clone()),
        (None, Some(s)) => Some(s.clone()),
        (None, None) => None,
    };
    base.href = legacy_format_parts(&base);
    base.href
}

fn parse_query_object_pairs(query: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if query.is_empty() {
        return pairs;
    }
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (key, value) = match part.find('=') {
            Some(i) => (&part[..i], &part[i + 1..]),
            None => (part, ""),
        };
        let key = key.replace('+', " ");
        let value = value.replace('+', " ");
        let key = percent_encoding::percent_decode_str(&key)
            .decode_utf8_lossy()
            .into_owned();
        let value = percent_encoding::percent_decode_str(&value)
            .decode_utf8_lossy()
            .into_owned();
        pairs.push((key, value));
    }
    pairs
}

fn set_optional_string(
    scope: &mut v8::PinScope,
    obj: v8::Local<v8::Object>,
    name: &str,
    value: &Option<String>,
) {
    let key = v8::String::new(scope, name).unwrap();
    match value {
        Some(v) => {
            let s = v8::String::new(scope, v).unwrap();
            obj.set(scope, key.into(), s.into());
        }
        None => {
            obj.set(scope, key.into(), v8::null(scope).into());
        }
    }
}

fn legacy_parts_to_js<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parts: &LegacyUrlParts,
    parse_query: bool,
) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    set_optional_string(scope, obj, "protocol", &parts.protocol);
    let slashes_key = v8::String::new(scope, "slashes").unwrap();
    match parts.slashes {
        Some(v) => {
            obj.set(scope, slashes_key.into(), v8::Boolean::new(scope, v).into());
        }
        None => {
            obj.set(scope, slashes_key.into(), v8::null(scope).into());
        }
    }
    set_optional_string(scope, obj, "auth", &parts.auth);
    set_optional_string(scope, obj, "host", &parts.host);
    set_optional_string(scope, obj, "port", &parts.port);
    set_optional_string(scope, obj, "hostname", &parts.hostname);
    set_optional_string(scope, obj, "hash", &parts.hash);
    set_optional_string(scope, obj, "search", &parts.search);
    if parse_query {
        let query_key = v8::String::new(scope, "query").unwrap();
        match &parts.query {
            Some(q) => {
                let query_obj = v8::Object::new(scope);
                let mut seen: Vec<(String, Vec<String>)> = Vec::new();
                for (k, v) in parse_query_object_pairs(q) {
                    if let Some((_, values)) = seen.iter_mut().find(|(key, _)| key == &k) {
                        values.push(v);
                    } else {
                        seen.push((k, vec![v]));
                    }
                }
                for (k, values) in seen {
                    let key = v8::String::new(scope, &k).unwrap();
                    if values.len() == 1 {
                        let val = v8::String::new(scope, &values[0]).unwrap();
                        query_obj.set(scope, key.into(), val.into());
                    } else {
                        let arr = v8::Array::new(scope, values.len() as i32);
                        for (i, v) in values.iter().enumerate() {
                            let val = v8::String::new(scope, v).unwrap();
                            arr.set_index(scope, i as u32, val.into());
                        }
                        query_obj.set(scope, key.into(), arr.into());
                    }
                }
                obj.set(scope, query_key.into(), query_obj.into());
            }
            None => {
                obj.set(scope, query_key.into(), v8::null(scope).into());
            }
        }
    } else {
        set_optional_string(scope, obj, "query", &parts.query);
    }
    set_optional_string(scope, obj, "pathname", &parts.pathname);
    set_optional_string(scope, obj, "path", &parts.path);
    let href_key = v8::String::new(scope, "href").unwrap();
    let href_val = v8::String::new(scope, &parts.href).unwrap();
    obj.set(scope, href_key.into(), href_val.into());
    obj
}

fn throw_invalid_arg_type(scope: &mut v8::PinScope, message: &str) {
    let msg = v8::String::new(scope, message).unwrap();
    let exception = v8::Exception::type_error(scope, msg);
    if let Some(error_object) = exception.to_object(scope) {
        if let (Some(code_key), Some(code_value)) = (
            v8::String::new(scope, "code"),
            v8::String::new(scope, "ERR_INVALID_ARG_TYPE"),
        ) {
            error_object.set(scope, code_key.into(), code_value.into());
        }
    }
    scope.throw_exception(exception);
}

fn received_type_label(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> String {
    if value.is_null() {
        "null".to_string()
    } else if value.is_undefined() {
        "undefined".to_string()
    } else if value.is_number() {
        format!(
            "type number ({})",
            value
                .to_string(scope)
                .map(|s| s.to_rust_string_lossy(scope))
                .unwrap_or_else(|| "NaN".to_string())
        )
    } else if value.is_boolean() {
        "type boolean".to_string()
    } else {
        js_type_name(scope, value)
    }
}

fn legacy_parse_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let input = args.get(0);
    if !input.is_string() {
        let received = received_type_label(scope, input);
        throw_invalid_arg_type(
            scope,
            &format!("The \"url\" argument must be of type string. Received {received}"),
        );
        return;
    }
    let url_str = input
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let parse_query = args.get(1).boolean_value(scope);
    let slashes_denote_host = args.get(2).boolean_value(scope);
    let parts = legacy_parse(&url_str, slashes_denote_host);
    let obj = legacy_parts_to_js(scope, &parts, parse_query);
    rv.set(obj.into());
}

fn object_optional_string(
    scope: &mut v8::PinScope,
    obj: v8::Local<v8::Object>,
    name: &str,
) -> Option<String> {
    let key = v8::String::new(scope, name).unwrap();
    let value = obj.get(scope, key.into())?;
    if value.is_undefined() || value.is_null() {
        return None;
    }
    value
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
}

fn is_whatwg_url(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>) -> bool {
    let global = scope.get_current_context().global(scope);
    let url_key = v8::String::new(scope, "URL").unwrap();
    if let Some(url_ctor_val) = global.get(scope, url_key.into()) {
        if let Ok(url_ctor) = v8::Local::<v8::Object>::try_from(url_ctor_val) {
            return obj.instance_of(scope, url_ctor).unwrap_or(false);
        }
    }
    false
}

fn parts_from_js_object(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>) -> LegacyUrlParts {
    let slashes_key = v8::String::new(scope, "slashes").unwrap();
    let slashes = obj.get(scope, slashes_key.into()).and_then(|v| {
        if v.is_boolean() {
            Some(v.boolean_value(scope))
        } else {
            None
        }
    });
    LegacyUrlParts {
        protocol: object_optional_string(scope, obj, "protocol"),
        slashes,
        auth: object_optional_string(scope, obj, "auth"),
        host: object_optional_string(scope, obj, "host"),
        port: object_optional_string(scope, obj, "port"),
        hostname: object_optional_string(scope, obj, "hostname"),
        hash: object_optional_string(scope, obj, "hash"),
        search: object_optional_string(scope, obj, "search"),
        query: object_optional_string(scope, obj, "query"),
        pathname: object_optional_string(scope, obj, "pathname"),
        path: object_optional_string(scope, obj, "path"),
        href: object_optional_string(scope, obj, "href").unwrap_or_default(),
    }
}

fn legacy_format_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let input = args.get(0);
    if input.is_string() {
        let s = input
            .to_string(scope)
            .map(|s| s.to_rust_string_lossy(scope))
            .unwrap_or_default();
        let formatted = legacy_format_parts(&legacy_parse(&s, false));
        rv.set(v8::String::new(scope, &formatted).unwrap().into());
        return;
    }
    if input.is_null() || input.is_undefined() || !input.is_object() {
        let received = received_type_label(scope, input);
        throw_invalid_arg_type(
            scope,
            &format!(
                "The \"urlObject\" argument must be one of type object or string. Received {received}"
            ),
        );
        return;
    }
    let obj = input.to_object(scope).unwrap();
    // node-fetch does `url.format(parsedURL)` on a WHATWG URL instance.
    if is_whatwg_url(scope, obj) {
        if let Some(href) = object_optional_string(scope, obj, "href") {
            rv.set(v8::String::new(scope, &href).unwrap().into());
            return;
        }
    }
    let formatted = legacy_format_parts(&parts_from_js_object(scope, obj));
    rv.set(v8::String::new(scope, &formatted).unwrap().into());
}

fn legacy_resolve_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let from_val = args.get(0);
    let to_val = args.get(1);
    if !from_val.is_string() {
        let received = received_type_label(scope, from_val);
        throw_invalid_arg_type(
            scope,
            &format!("The \"from\" argument must be of type string. Received {received}"),
        );
        return;
    }
    if !to_val.is_string() {
        let received = received_type_label(scope, to_val);
        throw_invalid_arg_type(
            scope,
            &format!("The \"to\" argument must be of type string. Received {received}"),
        );
        return;
    }
    let from = from_val
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let to = to_val
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let resolved = legacy_resolve(&from, &to);
    rv.set(v8::String::new(scope, &resolved).unwrap().into());
}

#[cfg(test)]
mod file_url_tests {
    use super::*;

    #[test]
    fn path_to_file_url_encodes_specials() {
        assert_eq!(
            path_to_file_url_href("/tmp/foo bar"),
            "file:///tmp/foo%20bar"
        );
        assert_eq!(
            path_to_file_url_href("/tmp/foo#bar"),
            "file:///tmp/foo%23bar"
        );
        assert_eq!(
            path_to_file_url_href("/tmp/foo?x=1"),
            "file:///tmp/foo%3Fx=1"
        );
    }

    #[test]
    fn file_url_to_path_roundtrip_and_host() {
        assert_eq!(
            file_url_to_path("file:///tmp/foo%20bar").unwrap(),
            "/tmp/foo bar"
        );
        assert_eq!(
            file_url_to_path("file://localhost/tmp/x").unwrap(),
            "/tmp/x"
        );
        assert_eq!(file_url_to_path("FILE:///tmp/x").unwrap(), "/tmp/x");
        assert!(matches!(
            file_url_to_path("http://example.com").unwrap_err(),
            FileUrlError::InvalidUrlScheme { .. }
        ));
        assert!(matches!(
            file_url_to_path("file://example.com/tmp").unwrap_err(),
            FileUrlError::InvalidFileUrlHost { .. }
        ));
    }
}

#[cfg(test)]
mod legacy_url_tests {
    use super::*;

    #[test]
    fn parse_http_with_auth_query_hash() {
        let p = legacy_parse("http://user:pass@example.com:8080/foo/bar?q=1#h", false);
        assert_eq!(p.protocol.as_deref(), Some("http:"));
        assert_eq!(p.slashes, Some(true));
        assert_eq!(p.auth.as_deref(), Some("user:pass"));
        assert_eq!(p.host.as_deref(), Some("example.com:8080"));
        assert_eq!(p.port.as_deref(), Some("8080"));
        assert_eq!(p.hostname.as_deref(), Some("example.com"));
        assert_eq!(p.pathname.as_deref(), Some("/foo/bar"));
        assert_eq!(p.search.as_deref(), Some("?q=1"));
        assert_eq!(p.query.as_deref(), Some("q=1"));
        assert_eq!(p.hash.as_deref(), Some("#h"));
        assert_eq!(p.path.as_deref(), Some("/foo/bar?q=1"));
        assert_eq!(p.href, "http://user:pass@example.com:8080/foo/bar?q=1#h");
        assert_eq!(
            legacy_format_parts(&p),
            "http://user:pass@example.com:8080/foo/bar?q=1#h"
        );
    }

    #[test]
    fn parse_relative_and_file_and_ipv6() {
        let rel = legacy_parse("/foo?bar=1", false);
        assert_eq!(rel.protocol, None);
        assert_eq!(rel.pathname.as_deref(), Some("/foo"));
        assert_eq!(rel.search.as_deref(), Some("?bar=1"));
        assert_eq!(rel.href, "/foo?bar=1");

        let file = legacy_parse("file:///tmp/x", false);
        assert_eq!(file.protocol.as_deref(), Some("file:"));
        assert_eq!(file.host.as_deref(), Some(""));
        assert_eq!(file.pathname.as_deref(), Some("/tmp/x"));

        let v6 = legacy_parse("http://[::1]:8080/x", false);
        assert_eq!(v6.hostname.as_deref(), Some("::1"));
        assert_eq!(v6.host.as_deref(), Some("[::1]:8080"));
        assert_eq!(v6.port.as_deref(), Some("8080"));
    }

    #[test]
    fn format_object_fields_and_resolve() {
        let parts = LegacyUrlParts {
            protocol: Some("https:".into()),
            slashes: None,
            auth: None,
            host: None,
            port: None,
            hostname: Some("example.com".into()),
            hash: Some("#h".into()),
            search: Some("?q=1".into()),
            query: None,
            pathname: Some("/a".into()),
            path: None,
            href: String::new(),
        };
        assert_eq!(legacy_format_parts(&parts), "https://example.com/a?q=1#h");
        assert_eq!(
            legacy_resolve("http://example.com/foo/bar", "baz"),
            "http://example.com/foo/baz"
        );
        assert_eq!(
            legacy_resolve("http://example.com/foo/bar/", "/x"),
            "http://example.com/x"
        );
        assert_eq!(
            legacy_resolve("http://example.com/one/two", "three"),
            "http://example.com/one/three"
        );
        assert_eq!(legacy_resolve("/one/two/three", "four"), "/one/two/four");
        assert_eq!(
            legacy_resolve("http://example.com/one?a=1", "?b=2"),
            "http://example.com/one?b=2"
        );
    }
}
