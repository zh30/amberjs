//! Value formatting shared by `console.*`, `util.inspect` and `util.format`.
//!
//! The layout rules follow `lib/internal/util/inspect.js` from Node.js 22 (MIT, Node.js
//! contributors), so output can be compared byte for byte. The port is native so that it works in
//! every isolate and context (worker consoles have no `util`), costs nothing at startup, and does
//! not depend on built-in prototypes that user code may have patched.
//!
//! Formatters return `None` when a JavaScript exception is pending. Callers must return to V8
//! without running more JavaScript, which rethrows it just as Node does.

use rusty_v8 as v8;
use std::collections::HashMap;

type Scope<'s, 'i> = v8::PinScope<'s, 'i>;
type Value<'s> = v8::Local<'s, v8::Value>;
type Object<'s> = v8::Local<'s, v8::Object>;
type Name<'s> = v8::Local<'s, v8::Name>;

/// Native stack one inspection may use. V8 only guards JavaScript frames, so unbounded depth would
/// otherwise overflow the thread. 512 KiB on top of V8's ~1 MiB limit fits the 2 MiB stacks used
/// by workers and tests.
const MAX_NATIVE_STACK: usize = 512 * 1024;
const MIN_LINE_LENGTH: usize = 16;
/// Matches Node's `buffer.INSPECT_MAX_BYTES`.
const BUFFER_MAX_BYTES: usize = 50;
const MAX_OUTPUT_PER_LEVEL: usize = 1 << 27;

/// Capitalised globals that V8 itself defines. Node uses the same set to tell user classes from
/// built-ins.
const BUILT_IN_OBJECTS: &[&str] = &[
    "Object",
    "Function",
    "Array",
    "Number",
    "Infinity",
    "NaN",
    "Boolean",
    "String",
    "Symbol",
    "Date",
    "Promise",
    "RegExp",
    "Error",
    "AggregateError",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
    "JSON",
    "Math",
    "Intl",
    "ArrayBuffer",
    "Atomics",
    "Uint8Array",
    "Int8Array",
    "Uint16Array",
    "Int16Array",
    "Uint32Array",
    "Int32Array",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Uint8ClampedArray",
    "BigUint64Array",
    "BigInt64Array",
    "DataView",
    "Map",
    "BigInt",
    "Set",
    "WeakMap",
    "WeakSet",
    "Proxy",
    "Reflect",
    "FinalizationRegistry",
    "WeakRef",
    "Iterator",
    "SharedArrayBuffer",
    "WebAssembly",
];

#[derive(Clone, Copy)]
enum Style {
    Special,
    Number,
    BigInt,
    Boolean,
    Undefined,
    Null,
    String,
    Symbol,
    Date,
    RegExp,
    Name,
}

impl Style {
    fn from_name(name: &str) -> Self {
        match name {
            "special" => Self::Special,
            "number" => Self::Number,
            "bigint" => Self::BigInt,
            "boolean" => Self::Boolean,
            "undefined" => Self::Undefined,
            "null" => Self::Null,
            "string" => Self::String,
            "symbol" => Self::Symbol,
            "date" => Self::Date,
            "regexp" => Self::RegExp,
            _ => Self::Name,
        }
    }

    fn paint(self, text: &str) -> String {
        let (open, close) = match self {
            Self::Special => (36, 39),
            Self::Number | Self::BigInt | Self::Boolean => (33, 39),
            Self::Undefined => (90, 39),
            Self::Null => (1, 22),
            Self::String | Self::Symbol => (32, 39),
            Self::Date => (35, 39),
            Self::RegExp => (31, 39),
            Self::Name => return text.to_string(),
        };
        format!("\u{1b}[{open}m{text}\u{1b}[{close}m")
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Compact {
    /// `compact: true`
    Full,
    /// `compact: <number>`; `false` is level 0.
    Level(f64),
}

#[derive(Clone, Copy)]
enum Sorted<'s> {
    No,
    Default,
    Comparator(v8::Local<'s, v8::Function>),
}

#[derive(Clone, Copy, PartialEq)]
enum Getters {
    Hide,
    All,
    WithoutSetter,
    WithSetter,
}

#[derive(Clone, Copy)]
pub(crate) struct InspectOptions<'s> {
    show_hidden: bool,
    /// `None` means unlimited.
    depth: Option<f64>,
    colors: bool,
    custom_inspect: bool,
    show_proxy: bool,
    max_array_length: f64,
    max_string_length: f64,
    break_length: f64,
    compact: Compact,
    sorted: Sorted<'s>,
    getters: Getters,
    numeric_separator: bool,
    /// The caller's object, when it carries keys that only custom inspect functions understand.
    user: Option<Object<'s>>,
}

impl<'s> InspectOptions<'s> {
    const NODE_DEFAULTS: Self = Self {
        show_hidden: false,
        depth: Some(2.0),
        colors: false,
        custom_inspect: true,
        show_proxy: false,
        max_array_length: 100.0,
        max_string_length: 10000.0,
        break_length: 80.0,
        compact: Compact::Level(3.0),
        sorted: Sorted::No,
        getters: Getters::Hide,
        numeric_separator: false,
        user: None,
    };

    /// Node's defaults plus anything assigned through `util.inspect.defaultOptions`.
    fn defaults(scope: &mut Scope<'s, '_>) -> Option<Self> {
        let mut options = Self::NODE_DEFAULTS;
        let inspect = inspect_function(scope)?;
        let overrides = get(scope, inspect.into(), "defaultOptions")?;
        if let Ok(overrides) = Object::try_from(overrides) {
            options.apply(scope, overrides)?;
            options.user = None;
        }
        Some(options)
    }

    fn apply(&mut self, scope: &mut Scope<'s, '_>, source: Object<'s>) -> Option<()> {
        for key in own_keys(scope, source, false)? {
            let value = source.get(scope, key.into())?;
            let truthy = value.boolean_value(scope);
            match key.to_rust_string_lossy(scope).as_str() {
                "showHidden" => self.show_hidden = truthy,
                "depth" => self.depth = optional_number(scope, value)?,
                "colors" => self.colors = truthy,
                "customInspect" => self.custom_inspect = truthy,
                "showProxy" => self.show_proxy = truthy,
                "maxArrayLength" => {
                    self.max_array_length =
                        optional_number(scope, value)?.map_or(f64::INFINITY, |n| n.max(0.0))
                }
                "maxStringLength" => {
                    self.max_string_length =
                        optional_number(scope, value)?.map_or(f64::INFINITY, |n| n.max(0.0))
                }
                "breakLength" => {
                    self.break_length = optional_number(scope, value)?.unwrap_or(f64::INFINITY)
                }
                "compact" => {
                    self.compact = if value.is_true() {
                        Compact::Full
                    } else if value.is_number() {
                        Compact::Level(value.number_value(scope)?)
                    } else {
                        Compact::Level(0.0)
                    }
                }
                "sorted" => {
                    self.sorted = match v8::Local::<v8::Function>::try_from(value) {
                        Ok(comparator) => Sorted::Comparator(comparator),
                        Err(_) if truthy => Sorted::Default,
                        Err(_) => Sorted::No,
                    }
                }
                "getters" => {
                    self.getters = if value.is_true() {
                        Getters::All
                    } else {
                        match value.to_rust_string_lossy(scope).as_str() {
                            "get" => Getters::WithoutSetter,
                            "set" => Getters::WithSetter,
                            _ => Getters::Hide,
                        }
                    }
                }
                "numericSeparator" => self.numeric_separator = truthy,
                "stylize" => {}
                _ => self.user = Some(source),
            }
        }
        Some(())
    }

    /// The options object handed to `[util.inspect.custom](depth, options, inspect)`.
    fn to_object(self, scope: &mut Scope<'s, '_>, depth: Value<'s>) -> Option<Object<'s>> {
        let result = v8::Object::new(scope);
        let colors: Value = v8::Boolean::new(scope, self.colors).into();
        let stylize = v8::Function::builder(stylize_callback)
            .data(colors)
            .build(scope)?;
        set(scope, result, "stylize", stylize.into())?;
        self.write_to(scope, result)?;
        set(scope, result, "depth", depth)?;
        if let Some(user) = self.user {
            for key in own_keys(scope, user, false)? {
                let value = user.get(scope, key.into())?;
                result.set(scope, key.into(), value)?;
            }
            set(scope, result, "depth", depth)?;
        }
        Some(result)
    }

    fn write_to(&self, scope: &mut Scope<'s, '_>, target: Object<'s>) -> Option<()> {
        let depth: Value = match self.depth {
            Some(depth) => v8::Number::new(scope, depth).into(),
            None => v8::null(scope).into(),
        };
        let compact: Value = match self.compact {
            Compact::Full => v8::Boolean::new(scope, true).into(),
            Compact::Level(level) if level == 0.0 => v8::Boolean::new(scope, false).into(),
            Compact::Level(level) => v8::Number::new(scope, level).into(),
        };
        let sorted: Value = match self.sorted {
            Sorted::No => v8::Boolean::new(scope, false).into(),
            Sorted::Default => v8::Boolean::new(scope, true).into(),
            Sorted::Comparator(comparator) => comparator.into(),
        };
        let getters: Value = match self.getters {
            Getters::Hide => v8::Boolean::new(scope, false).into(),
            Getters::All => v8::Boolean::new(scope, true).into(),
            Getters::WithoutSetter => v8::String::new(scope, "get")?.into(),
            Getters::WithSetter => v8::String::new(scope, "set")?.into(),
        };
        for (key, flag) in [
            ("showHidden", self.show_hidden),
            ("colors", self.colors),
            ("customInspect", self.custom_inspect),
            ("showProxy", self.show_proxy),
            ("numericSeparator", self.numeric_separator),
        ] {
            let value = v8::Boolean::new(scope, flag).into();
            set(scope, target, key, value)?;
        }
        for (key, number) in [
            ("maxArrayLength", self.max_array_length),
            ("maxStringLength", self.max_string_length),
            ("breakLength", self.break_length),
        ] {
            let value = v8::Number::new(scope, number).into();
            set(scope, target, key, value)?;
        }
        set(scope, target, "depth", depth)?;
        set(scope, target, "compact", compact)?;
        set(scope, target, "sorted", sorted)?;
        set(scope, target, "getters", getters)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    /// `key: value` entries.
    Object,
    /// Array items, printed without their key.
    ArrayItem,
    /// Extra keys on an array-like value; long lists are grouped into columns.
    ArrayExtras,
}

enum Body {
    Empty,
    Array,
    TypedArray,
    Set,
    Map,
    Iterator,
    ArrayBuffer,
    Promise,
    WeakEntries,
    WeakUnknown,
    Namespace,
}

struct Inspector<'s> {
    options: InspectOptions<'s>,
    seen: Vec<Object<'s>>,
    circular: Vec<Object<'s>>,
    indentation: usize,
    current_depth: usize,
    output_per_level: HashMap<usize, usize>,
    stack_base: usize,
}

fn stack_position() -> usize {
    let marker = 0u8;
    std::hint::black_box(&marker) as *const u8 as usize
}

fn inspect<'s>(
    scope: &mut Scope<'s, '_>,
    value: Value<'s>,
    options: InspectOptions<'s>,
) -> Option<String> {
    Inspector {
        options,
        seen: Vec::new(),
        circular: Vec::new(),
        indentation: 0,
        current_depth: 0,
        output_per_level: HashMap::new(),
        stack_base: stack_position(),
    }
    .value(scope, value, 0, false)
}

impl<'s> Inspector<'s> {
    fn stylize(&self, text: &str, style: Style) -> String {
        if self.options.colors {
            style.paint(text)
        } else {
            text.to_string()
        }
    }

    fn special(&self, text: &str) -> String {
        self.stylize(text, Style::Special)
    }

    fn beyond_depth(&self, level: usize) -> bool {
        self.options.depth.is_some_and(|depth| level as f64 > depth)
    }

    fn array_limit(&self, length: usize) -> usize {
        // Float-to-int casts saturate, so Infinity becomes usize::MAX.
        length.min(self.options.max_array_length as usize)
    }

    fn value(
        &mut self,
        scope: &mut Scope<'s, '_>,
        value: Value<'s>,
        level: usize,
        inside_typed_array: bool,
    ) -> Option<String> {
        let Ok(object) = Object::try_from(value) else {
            return self.primitive(scope, value, self.options.colors);
        };

        // Look through proxies first so that no user trap runs.
        let mut target = object;
        while let Ok(proxy) = v8::Local::<v8::Proxy>::try_from(target) {
            if proxy.is_revoked() {
                return Some(self.special("<Revoked Proxy>"));
            }
            if self.options.show_proxy {
                return self.proxy(scope, proxy, level);
            }
            target = Object::try_from(proxy.get_target(scope)).ok()?;
        }

        if self.options.custom_inspect {
            let symbol = custom_inspect_symbol(scope)?;
            let custom = target.get(scope, symbol.into())?;
            let inspect = inspect_function(scope)?;
            match v8::Local::<v8::Function>::try_from(custom) {
                Ok(custom)
                    if !custom.strict_equals(inspect.into())
                        && !is_own_prototype(scope, target)? =>
                {
                    let depth: Value = match self.options.depth {
                        Some(depth) => v8::Number::new(scope, depth - level as f64).into(),
                        None => v8::null(scope).into(),
                    };
                    let options = self.options.to_object(scope, depth)?;
                    let result =
                        custom.call(scope, value, &[depth, options.into(), inspect.into()])?;
                    if !result.strict_equals(value) {
                        if !result.is_string() {
                            return self.value(scope, result, level, false);
                        }
                        let text = result.to_rust_string_lossy(scope);
                        return Some(self.indent_lines(text));
                    }
                }
                _ if is_buffer(scope, target)? => return self.buffer(scope, target),
                _ => {}
            }
        }

        if self.seen.contains(&target) {
            let index = match self.circular.iter().position(|seen| *seen == target) {
                Some(index) => index + 1,
                None => {
                    self.circular.push(target);
                    self.circular.len()
                }
            };
            return Some(self.special(&format!("[Circular *{index}]")));
        }

        self.object(scope, target, level, inside_typed_array)
    }

    fn indent_lines(&self, text: String) -> String {
        if self.indentation == 0 || !text.contains('\n') {
            return text;
        }
        text.replace('\n', &format!("\n{}", " ".repeat(self.indentation)))
    }

    fn proxy(
        &mut self,
        scope: &mut Scope<'s, '_>,
        proxy: v8::Local<'s, v8::Proxy>,
        level: usize,
    ) -> Option<String> {
        if self.beyond_depth(level) || self.stack_exhausted() {
            return Some(self.special("Proxy [Array]"));
        }
        let level = level + 1;
        let (target, handler) = (proxy.get_target(scope), proxy.get_handler(scope));
        self.indentation += 2;
        let parts = vec![
            self.value(scope, target, level, false)?,
            self.value(scope, handler, level, false)?,
        ];
        self.indentation -= 2;
        self.layout(
            scope,
            parts,
            "",
            ("Proxy [", "]"),
            Layout::ArrayExtras,
            level,
            None,
        )
    }

    fn buffer(&mut self, scope: &mut Scope<'s, '_>, buffer: Object<'s>) -> Option<String> {
        let bytes = view_bytes(buffer);
        let mut text = hex(&bytes, BUFFER_MAX_BYTES);
        if bytes.len() > BUFFER_MAX_BYTES {
            text.push_str(&format!(
                " ... {}",
                count(bytes.len() - BUFFER_MAX_BYTES, "more byte")
            ));
        }
        let extras = own_non_index_keys(scope, buffer, self.options.show_hidden)?;
        for (index, key) in extras.into_iter().enumerate() {
            if index > 0 || !bytes.is_empty() {
                text.push_str(", ");
            }
            text.push_str(&self.property(scope, buffer, 0, key, Layout::Object, None, buffer)?);
        }
        Some(format!("<Buffer {text}>"))
    }

    fn stack_exhausted(&self) -> bool {
        self.stack_base.abs_diff(stack_position()) > MAX_NATIVE_STACK
    }

    fn object(
        &mut self,
        scope: &mut Scope<'s, '_>,
        object: Object<'s>,
        level: usize,
        inside_typed_array: bool,
    ) -> Option<String> {
        let value: Value = object.into();
        let show_hidden = self.options.show_hidden;
        let mut proto_props = Vec::new();
        let constructor = self.constructor_name(
            scope,
            object,
            level,
            (show_hidden && !self.beyond_depth(level)).then_some(&mut proto_props),
        )?;
        let constructor = constructor.as_deref();
        let tag = to_string_tag(scope, object, show_hidden)?;

        if self.stack_exhausted() {
            let name = context_prefix(object, constructor, &tag, scope);
            return Some(self.special(&format!(
                "[{}: Inspection interrupted prematurely. Maximum call stack size exceeded.]",
                name.trim_end()
            )));
        }

        let mut base = String::new();
        let mut body = Body::Empty;
        let mut open = String::from("{");
        let mut close = "}";
        let mut layout = Layout::Object;
        let mut extra_keys: &[&str] = &[];
        let mut inside_typed_array = inside_typed_array;
        let mut keys;

        let iterator = v8::Symbol::get_iterator(scope);
        let iterable = constructor.is_none() || object.has(scope, iterator.into())?;

        if iterable && value.is_array() {
            let length = array_length(object);
            let prefix = if constructor != Some("Array") || !tag.is_empty() {
                prefix(constructor, &tag, "Array", &format!("({length})"))
            } else {
                String::new()
            };
            keys = own_non_index_keys(scope, object, show_hidden)?;
            open = format!("{prefix}[");
            close = "]";
            if length == 0 && keys.is_empty() && proto_props.is_empty() {
                return Some(format!("{open}]"));
            }
            layout = Layout::ArrayExtras;
            body = Body::Array;
        } else if iterable && (value.is_set() || value.is_map()) {
            let (kind, size) = match v8::Local::<v8::Map>::try_from(value) {
                Ok(map) => ("Map", map.size()),
                Err(_) => ("Set", v8::Local::<v8::Set>::try_from(value).ok()?.size()),
            };
            let prefix = prefix(constructor, &tag, kind, &format!("({size})"));
            keys = own_keys(scope, object, show_hidden)?;
            open = format!("{prefix}{{");
            if size == 0 && keys.is_empty() && proto_props.is_empty() {
                return Some(format!("{open}}}"));
            }
            body = if value.is_map() { Body::Map } else { Body::Set };
        } else if iterable && value.is_typed_array() {
            let length = v8::Local::<v8::TypedArray>::try_from(value).ok()?.length();
            let fallback = typed_array_name(value);
            let prefix = prefix(constructor, &tag, fallback, &format!("({length})"));
            keys = own_non_index_keys(scope, object, show_hidden)?;
            open = format!("{prefix}[");
            close = "]";
            if length == 0 && keys.is_empty() && !show_hidden {
                return Some(format!("{open}]"));
            }
            layout = Layout::ArrayExtras;
            body = Body::TypedArray;
            if show_hidden {
                extra_keys = &[
                    "BYTES_PER_ELEMENT",
                    "length",
                    "byteLength",
                    "byteOffset",
                    "buffer",
                ];
                inside_typed_array = true;
            }
        } else if iterable && (value.is_map_iterator() || value.is_set_iterator()) {
            let kind = if value.is_map_iterator() {
                "Map Iterator"
            } else {
                "Set Iterator"
            };
            keys = own_keys(scope, object, show_hidden)?;
            open = if tag == kind || tag.is_empty() {
                format!("[{kind}] {{")
            } else {
                format!("[{tag}] [{kind}] {{")
            };
            body = Body::Iterator;
        } else {
            keys = own_keys(scope, object, show_hidden)?;
            if let Some(concealed) = concealed_key(scope, object) {
                keys.retain(|key| *key != concealed);
            }
            let bare = proto_props.is_empty();
            if let Ok(function) = v8::Local::<v8::Function>::try_from(value) {
                base = self.function_base(scope, function, constructor, &tag)?;
                if keys.is_empty() && bare {
                    return Some(self.special(&base));
                }
            } else if constructor == Some("Object") {
                if value.is_arguments_object() {
                    open = "[Arguments] {".into();
                } else if !tag.is_empty() {
                    open = format!("{}{{", prefix(constructor, &tag, "Object", ""));
                }
                if keys.is_empty() && bare {
                    return Some(format!("{open}}}"));
                }
            } else if let Ok(regexp) = v8::Local::<v8::RegExp>::try_from(value) {
                let source = regexp.get_source(scope).to_rust_string_lossy(scope);
                let flags = get(scope, object, "flags")?.to_rust_string_lossy(scope);
                base = format!("/{source}/{flags}");
                let prefix = prefix(constructor, &tag, "RegExp", "");
                if prefix != "RegExp " {
                    base.insert_str(0, &prefix);
                }
                if (keys.is_empty() && bare) || self.beyond_depth(level) {
                    return Some(self.stylize(&base, Style::RegExp));
                }
            } else if let Ok(date) = v8::Local::<v8::Date>::try_from(value) {
                base = iso_date(date.value_of());
                let prefix = prefix(constructor, &tag, "Date", "");
                if prefix != "Date " {
                    base.insert_str(0, &prefix);
                }
                if keys.is_empty() && bare {
                    return Some(self.stylize(&base, Style::Date));
                }
            } else if is_error(scope, value) {
                base = self.error(scope, object, constructor, &tag, &mut keys)?;
                if keys.is_empty() && bare {
                    return Some(base);
                }
            } else if value.is_array_buffer() || value.is_shared_array_buffer() {
                let kind = if value.is_array_buffer() {
                    "ArrayBuffer"
                } else {
                    "SharedArrayBuffer"
                };
                let prefix = prefix(constructor, &tag, kind, "");
                if !inside_typed_array {
                    body = Body::ArrayBuffer;
                } else if keys.is_empty() && bare {
                    let length = get(scope, object, "byteLength")?;
                    let length = self.primitive(scope, length, self.options.colors)?;
                    return Some(format!("{prefix}{{ [byteLength]: {length} }}"));
                }
                open = format!("{prefix}{{");
                extra_keys = &["byteLength"];
            } else if value.is_data_view() {
                open = format!("{}{{", prefix(constructor, &tag, "DataView", ""));
                extra_keys = &["byteLength", "byteOffset", "buffer"];
            } else if value.is_promise() {
                open = format!("{}{{", prefix(constructor, &tag, "Promise", ""));
                body = Body::Promise;
            } else if value.is_weak_set() || value.is_weak_map() {
                let kind = if value.is_weak_set() {
                    "WeakSet"
                } else {
                    "WeakMap"
                };
                open = format!("{}{{", prefix(constructor, &tag, kind, ""));
                body = if show_hidden {
                    Body::WeakEntries
                } else {
                    Body::WeakUnknown
                };
            } else if value.is_module_namespace_object() {
                open = format!("{}{{", prefix(constructor, &tag, "Module", ""));
                body = Body::Namespace;
            } else if let Some(kind) = boxed_kind(value) {
                base = self.boxed_base(scope, object, kind, &mut keys, constructor, &tag)?;
                if keys.is_empty() && bare {
                    return Some(base);
                }
            } else {
                if keys.is_empty() && bare {
                    if let Ok(external) = v8::Local::<v8::External>::try_from(value) {
                        let address = external.value() as usize;
                        return Some(self.special(&format!("[External: {address:x}]")));
                    }
                    let prefix = context_prefix(object, constructor, &tag, scope);
                    return Some(format!("{prefix}{{}}"));
                }
                open = format!("{}{{", context_prefix(object, constructor, &tag, scope));
            }
        }

        if self.beyond_depth(level) {
            let name = context_prefix(object, constructor, &tag, scope);
            let name = name.strip_suffix(' ').unwrap_or(&name);
            return Some(match constructor {
                Some(_) => self.special(&format!("[{name}]")),
                None => self.special(name),
            });
        }

        let level = level + 1;
        self.seen.push(object);
        self.current_depth = level;

        let mut output = match body {
            Body::Empty => Vec::new(),
            Body::Array => self.array(scope, object, level)?,
            Body::TypedArray => self.typed_array(scope, object)?,
            Body::Set => {
                let entries = v8::Local::<v8::Set>::try_from(value).ok()?.as_array(scope);
                self.list_entries(scope, entries, level, false)?
            }
            Body::Map => {
                let entries = v8::Local::<v8::Map>::try_from(value).ok()?.as_array(scope);
                self.map_entries(scope, entries, level, false)?
            }
            Body::Iterator => match object.preview_entries(scope) {
                (Some(entries), true) => {
                    open = open.replace(" Iterator] {", " Entries] {");
                    self.pair_entries(scope, entries, level)?
                }
                (Some(entries), false) => self.list_entries(scope, entries, level, false)?,
                (None, _) => Vec::new(),
            },
            Body::ArrayBuffer => self.array_buffer(value),
            Body::Promise => self.promise(scope, value, level)?,
            Body::WeakEntries => match object.preview_entries(scope).0 {
                Some(entries) if value.is_weak_map() => {
                    self.map_entries(scope, entries, level, true)?
                }
                Some(entries) => self.list_entries(scope, entries, level, true)?,
                None => Vec::new(),
            },
            Body::WeakUnknown => vec![self.special("<items unknown>")],
            Body::Namespace => {
                let keys = std::mem::take(&mut keys);
                self.namespace(scope, object, level, keys)?
            }
        };

        for key in extra_keys {
            let extra = extra_property(scope, object, key)?;
            self.indentation += 2;
            let text = self.value(scope, extra, level, inside_typed_array)?;
            self.indentation -= 2;
            let key = self.stylize(&format!("[{key}]"), Style::String);
            output.push(format!("{key}: {text}"));
        }
        for key in &keys {
            output.push(self.property(scope, object, level, *key, layout, None, object)?);
        }
        output.append(&mut proto_props);
        self.seen.pop();

        if let Some(index) = self.circular.iter().position(|seen| *seen == object) {
            let reference = self.special(&format!("<ref *{}>", index + 1));
            if self.options.compact == Compact::Full {
                open = format!("{reference} {open}");
            } else if base.is_empty() {
                base = reference;
            } else {
                base = format!("{reference} {base}");
            }
        }

        if layout == Layout::Object {
            self.sort(scope, &mut output)?;
        } else if keys.len() > 1 {
            let mut extras = output.split_off(output.len() - keys.len());
            self.sort(scope, &mut extras)?;
            output.append(&mut extras);
        }

        let result = self.layout(
            scope,
            output,
            &base,
            (&open, close),
            layout,
            level,
            Some(object),
        )?;
        let written = self.output_per_level.entry(self.indentation).or_default();
        *written += result.len();
        if *written > MAX_OUTPUT_PER_LEVEL {
            self.options.depth = Some(-1.0);
        }
        Some(result)
    }

    fn sort(&self, scope: &mut Scope<'s, '_>, entries: &mut Vec<String>) -> Option<()> {
        match self.options.sorted {
            Sorted::No => {}
            Sorted::Default => sort_utf16(entries),
            Sorted::Comparator(comparator) => {
                let items: Vec<Value> = entries
                    .iter()
                    .map(|entry| v8::String::new(scope, entry).map(Into::into))
                    .collect::<Option<_>>()?;
                let array = v8::Array::new_with_elements(scope, &items);
                let sort = get(scope, array.into(), "sort")?;
                let sort = v8::Local::<v8::Function>::try_from(sort).ok()?;
                sort.call(scope, array.into(), &[comparator.into()])?;
                for (index, entry) in entries.iter_mut().enumerate() {
                    *entry = array
                        .get_index(scope, index as u32)?
                        .to_rust_string_lossy(scope);
                }
            }
        }
        Some(())
    }

    /// Name of the class `object` belongs to, or `None` for a null prototype. With `proto_props`
    /// set (`showHidden`), non-method members of user-defined prototypes are collected too.
    fn constructor_name(
        &mut self,
        scope: &mut Scope<'s, '_>,
        object: Object<'s>,
        level: usize,
        mut proto_props: Option<&mut Vec<String>>,
    ) -> Option<Option<String>> {
        let mut current = Some(object);
        let mut first_proto: Option<Option<Object<'s>>> = None;
        while let Some(holder) = current {
            if let Some((constructor, name)) = own_constructor(scope, holder)? {
                if !name.is_empty() && is_instance_of(scope, object.into(), constructor.into()) {
                    if let Some(props) = proto_props.as_deref_mut() {
                        if first_proto != Some(Some(holder))
                            || !BUILT_IN_OBJECTS.contains(&name.as_str())
                        {
                            let start = first_proto.flatten().unwrap_or(object);
                            self.prototype_properties(scope, object, start, level, props)?;
                        }
                    }
                    return Some(Some(name));
                }
            }
            current = prototype_of(scope, holder)?;
            first_proto.get_or_insert(current);
        }

        let Some(first_proto) = first_proto.flatten() else {
            return Some(None);
        };
        let name = object.get_constructor_name().to_rust_string_lossy(scope);
        if self.beyond_depth(level) || self.stack_exhausted() {
            return Some(Some(format!("{name} <Complex prototype>")));
        }
        let proto_name = match self.constructor_name(scope, first_proto, level + 1, proto_props)? {
            Some(proto_name) => proto_name,
            None => {
                let mut options = self.options;
                options.custom_inspect = false;
                options.depth = Some(-1.0);
                inspect(scope, first_proto.into(), options)?
            }
        };
        Some(Some(format!("{name} <{proto_name}>")))
    }

    fn prototype_properties(
        &mut self,
        scope: &mut Scope<'s, '_>,
        main: Object<'s>,
        start: Object<'s>,
        level: usize,
        output: &mut Vec<String>,
    ) -> Option<()> {
        let mut holder = start;
        let mut shadowed: Vec<Name<'s>> = Vec::new();
        // Node shows at most three prototype layers.
        for depth in 0..3 {
            if depth != 0 || main == holder {
                match prototype_of(scope, holder)? {
                    Some(proto) => holder = proto,
                    None => return Some(()),
                }
                if let Some((_, name)) = own_constructor(scope, holder)? {
                    if BUILT_IN_OBJECTS.contains(&name.as_str()) {
                        return Some(());
                    }
                }
            }
            let keys = own_keys(scope, holder, true)?;
            self.seen.push(main);
            for key in &keys {
                if (key.is_string() && key.to_rust_string_lossy(scope) == "constructor")
                    || main.has_own_property(scope, *key)?
                    || shadowed.contains(key)
                {
                    continue;
                }
                let Some(descriptor) = own_descriptor(scope, holder, *key)? else {
                    continue;
                };
                if get(scope, descriptor, "value")?.is_function() {
                    continue;
                }
                let text = self.property(
                    scope,
                    holder,
                    level,
                    *key,
                    Layout::Object,
                    Some(descriptor),
                    main,
                )?;
                output.push(if self.options.colors {
                    format!("\u{1b}[2m{text}\u{1b}[22m")
                } else {
                    text
                });
            }
            self.seen.pop();
            shadowed.extend(keys);
        }
        Some(())
    }

    fn function_base(
        &mut self,
        scope: &mut Scope<'s, '_>,
        function: v8::Local<'s, v8::Function>,
        constructor: Option<&str>,
        tag: &str,
    ) -> Option<String> {
        let object: Object = function.into();
        let name = get(scope, object, "name")?;
        if is_class(scope, function) {
            let has_name = has_own(scope, object, "name")? && name.boolean_value(scope);
            let name = if has_name {
                name.to_rust_string_lossy(scope)
            } else {
                "(anonymous)".into()
            };
            let mut base = format!("class {name}");
            if let Some(constructor) = constructor.filter(|name| *name != "Function") {
                base.push_str(&format!(" [{constructor}]"));
            }
            if !tag.is_empty() && constructor != Some(tag) {
                base.push_str(&format!(" [{tag}]"));
            }
            if constructor.is_none() {
                base.push_str(" extends [null prototype]");
            } else if let Some(parent) = prototype_of(scope, object)? {
                let parent = get(scope, parent, "name")?;
                if parent.boolean_value(scope) {
                    base.push_str(&format!(" extends {}", parent.to_rust_string_lossy(scope)));
                }
            }
            return Some(format!("[{base}]"));
        }

        let kind = match (
            function.is_async_function(),
            function.is_generator_function(),
        ) {
            (true, true) => "AsyncGeneratorFunction",
            (true, false) => "AsyncFunction",
            (false, true) => "GeneratorFunction",
            (false, false) => "Function",
        };
        let mut base = format!("[{kind}");
        if constructor.is_none() {
            base.push_str(" (null prototype)");
        }
        if !name.is_string() {
            let name = self.value(scope, name, 0, false)?;
            base.push_str(&format!(": {name}"));
        } else {
            match name.to_rust_string_lossy(scope).as_str() {
                "" => base.push_str(" (anonymous)"),
                name => base.push_str(&format!(": {name}")),
            }
        }
        base.push(']');
        if let Some(constructor) = constructor.filter(|name| *name != kind) {
            base.push_str(&format!(" {constructor}"));
        }
        if !tag.is_empty() && constructor != Some(tag) {
            base.push_str(&format!(" [{tag}]"));
        }
        Some(base)
    }

    fn boxed_base(
        &self,
        scope: &mut Scope<'s, '_>,
        object: Object<'s>,
        (kind, style): (&str, Style),
        keys: &mut Vec<Name<'s>>,
        constructor: Option<&str>,
        tag: &str,
    ) -> Option<String> {
        let primitive = unbox(scope, object, kind)?;
        if let Ok(string) = v8::Local::<v8::String>::try_from(primitive) {
            // The characters are own index keys; they come first and repeat the value.
            keys.drain(..string.length().min(keys.len()));
        }
        let mut base = format!("[{kind}");
        match constructor {
            Some(constructor) if constructor == kind => {}
            Some(constructor) => base.push_str(&format!(" ({constructor})")),
            None => base.push_str(" (null prototype)"),
        }
        let primitive = self.primitive(scope, primitive, false)?;
        base.push_str(&format!(": {primitive}]"));
        if !tag.is_empty() && constructor != Some(tag) {
            base.push_str(&format!(" [{tag}]"));
        }
        Some(if keys.is_empty() {
            self.stylize(&base, style)
        } else {
            base
        })
    }

    fn stack_text(&mut self, scope: &mut Scope<'s, '_>, error: Object<'s>) -> Option<String> {
        let stack = get_quietly(scope, error, "stack");
        match stack {
            Some(stack) if stack.is_string() && stack.boolean_value(scope) => {
                Some(stack.to_rust_string_lossy(scope))
            }
            Some(stack) if stack.boolean_value(scope) => {
                let header = error_to_string(scope, error);
                self.seen.push(error);
                self.indentation += 4;
                let stack = self.value(scope, stack, 0, false)?;
                self.indentation -= 4;
                self.seen.pop();
                Some(format!("{header}\n    {stack}"))
            }
            _ => Some(error_to_string(scope, error)),
        }
    }

    fn error(
        &mut self,
        scope: &mut Scope<'s, '_>,
        error: Object<'s>,
        constructor: Option<&str>,
        tag: &str,
        keys: &mut Vec<Name<'s>>,
    ) -> Option<String> {
        let mut stack = self.stack_text(scope, error)?;
        let message = get_quietly(scope, error, "message");
        let name = get_quietly(scope, error, "name");

        if !self.options.show_hidden && !keys.is_empty() {
            keys.retain(|key| {
                let hidden_by = match key.to_rust_string_lossy(scope).as_str() {
                    _ if !key.is_string() => return true,
                    "stack" => return false,
                    "message" => message,
                    "name" => name,
                    _ => return true,
                };
                // Keep the key only when the stack does not already show it.
                hidden_by.is_none_or(|value| {
                    value.is_string() && !stack.contains(&value.to_rust_string_lossy(scope))
                })
            });
        }

        for (key, only_arrays) in [("cause", false), ("errors", true)] {
            if !has_own(scope, error, key)? {
                continue;
            }
            if only_arrays && !get_quietly(scope, error, key).is_some_and(|value| value.is_array())
            {
                continue;
            }
            let key: Name = v8::String::new(scope, key)?.into();
            if !keys.contains(&key) {
                keys.push(key);
            }
        }

        let name = name.filter(|name| !name.is_null_or_undefined());
        stack = improve_stack(scope, stack, constructor, name, tag);

        let message = message
            .filter(|message| message.is_string())
            .map(|message| message.to_rust_string_lossy(scope))
            .unwrap_or_default();
        // Frames start after the message, which may itself contain "\n    at".
        let search_from = match stack.find(&message) {
            Some(position) if position > 0 && !message.is_empty() => position + message.len(),
            _ => 0,
        };
        match stack[search_from..].find("\n    at") {
            None => stack = format!("[{stack}]"),
            Some(offset) => {
                let start = search_from + offset;
                let frames = self.stack_frames(scope, error, &stack[start + 1..])?;
                stack = format!("{}\n{}", &stack[..start], frames.join("\n"));
            }
        }
        Some(self.indent_lines(stack))
    }

    /// Splits a stack into lines, eliding the run it shares with the error's `cause`.
    fn stack_frames(
        &mut self,
        scope: &mut Scope<'s, '_>,
        error: Object<'s>,
        stack: &str,
    ) -> Option<Vec<String>> {
        let mut frames: Vec<String> = stack.split('\n').map(str::to_string).collect();
        let cause = get_quietly(scope, error, "cause").filter(|cause| is_error(scope, *cause));
        if let Some(cause) = cause.and_then(|cause| Object::try_from(cause).ok()) {
            let cause = self.stack_text(scope, cause)?;
            if let Some(start) = cause.find("\n    at") {
                let cause: Vec<&str> = cause[start + 1..].split('\n').collect();
                if let Some((offset, length)) = shared_frames(&frames, &cause) {
                    let skipped = length - 2;
                    let note = format!("    ... {skipped} lines matching cause stack trace ...");
                    let note = self.stylize(&note, Style::Undefined);
                    frames.splice(offset + 1..offset + 1 + skipped, [note]);
                }
            }
        }
        Some(frames)
    }

    fn array(
        &mut self,
        scope: &mut Scope<'s, '_>,
        array: Object<'s>,
        level: usize,
    ) -> Option<Vec<String>> {
        let length = array_length(array);
        let limit = self.array_limit(length);
        let mut output = Vec::new();
        for index in 0..limit {
            let key = index_key(scope, index)?;
            let Some(descriptor) = own_descriptor(scope, array, key)? else {
                return self.sparse_array(scope, array, level, limit, output);
            };
            output.push(self.property(
                scope,
                array,
                level,
                key,
                Layout::ArrayItem,
                Some(descriptor),
                array,
            )?);
        }
        if length > limit {
            output.push(remaining_items(length - limit));
        }
        Some(output)
    }

    /// Continues an array from its first hole. Holes count as one entry per run.
    fn sparse_array(
        &mut self,
        scope: &mut Scope<'s, '_>,
        array: Object<'s>,
        level: usize,
        limit: usize,
        mut output: Vec<String>,
    ) -> Option<Vec<String>> {
        let length = array_length(array);
        let mut index = output.len();
        for key in own_keys(scope, array, false)?.into_iter().skip(index) {
            if output.len() >= limit {
                break;
            }
            // Integer keys come first, in order; anything else ends the array part.
            let text = key.to_rust_string_lossy(scope);
            let Some(position) = array_index(&text).filter(|_| key.is_string()) else {
                break;
            };
            if position != index {
                let holes = format!("<{}>", count(position - index, "empty item"));
                output.push(self.stylize(&holes, Style::Undefined));
                index = position;
                if output.len() == limit {
                    break;
                }
            }
            output.push(self.property(scope, array, level, key, Layout::ArrayItem, None, array)?);
            index += 1;
        }
        let remaining = length - index;
        if remaining > 0 {
            output.push(if output.len() == limit {
                remaining_items(remaining)
            } else {
                let holes = format!("<{}>", count(remaining, "empty item"));
                self.stylize(&holes, Style::Undefined)
            });
        }
        Some(output)
    }

    fn typed_array(&self, scope: &mut Scope<'s, '_>, array: Object<'s>) -> Option<Vec<String>> {
        let length = v8::Local::<v8::TypedArray>::try_from(array).ok()?.length();
        let limit = self.array_limit(length);
        let mut output = Vec::new();
        for index in 0..limit {
            let item = array.get_index(scope, index as u32)?;
            output.push(self.primitive(scope, item, self.options.colors)?);
        }
        if length > limit {
            output.push(remaining_items(length - limit));
        }
        Some(output)
    }

    fn array_buffer(&self, value: Value<'s>) -> Vec<String> {
        let Some(bytes) = buffer_bytes(value) else {
            return vec![self.special("(detached)")];
        };
        let limit = self.array_limit(bytes.len());
        let mut contents = hex(&bytes, limit);
        if bytes.len() > limit {
            contents.push_str(&format!(" ... {}", count(bytes.len() - limit, "more byte")));
        }
        vec![format!("{}: <{contents}>", self.special("[Uint8Contents]"))]
    }

    fn promise(
        &mut self,
        scope: &mut Scope<'s, '_>,
        value: Value<'s>,
        level: usize,
    ) -> Option<Vec<String>> {
        let promise = v8::Local::<v8::Promise>::try_from(value).ok()?;
        let state = promise.state();
        if state == v8::PromiseState::Pending {
            return Some(vec![self.special("<pending>")]);
        }
        let result = promise.result(scope);
        self.indentation += 2;
        let text = self.value(scope, result, level, false)?;
        self.indentation -= 2;
        Some(vec![if state == v8::PromiseState::Rejected {
            format!("{} {text}", self.special("<rejected>"))
        } else {
            text
        }])
    }

    /// Set members and non-pair iterators.
    fn list_entries(
        &mut self,
        scope: &mut Scope<'s, '_>,
        entries: v8::Local<'s, v8::Array>,
        level: usize,
        weak: bool,
    ) -> Option<Vec<String>> {
        let length = entries.length() as usize;
        let limit = self.array_limit(length);
        let mut output = Vec::new();
        self.indentation += 2;
        for index in 0..limit {
            let entry = entries.get_index(scope, index as u32)?;
            output.push(self.value(scope, entry, level, false)?);
        }
        self.indentation -= 2;
        self.finish_entries(&mut output, length - limit, weak);
        Some(output)
    }

    /// Map members. V8 returns them as a flat `[key, value, …]` array.
    fn map_entries(
        &mut self,
        scope: &mut Scope<'s, '_>,
        entries: v8::Local<'s, v8::Array>,
        level: usize,
        weak: bool,
    ) -> Option<Vec<String>> {
        let length = entries.length() as usize / 2;
        let limit = self.array_limit(length);
        let mut output = Vec::new();
        self.indentation += 2;
        for index in 0..limit {
            let (key, value) = self.pair(scope, entries, index, level)?;
            output.push(format!("{key} => {value}"));
        }
        self.indentation -= 2;
        self.finish_entries(&mut output, length - limit, weak);
        Some(output)
    }

    /// Entries of `map.entries()` / `set.entries()` iterators.
    fn pair_entries(
        &mut self,
        scope: &mut Scope<'s, '_>,
        entries: v8::Local<'s, v8::Array>,
        level: usize,
    ) -> Option<Vec<String>> {
        let length = entries.length() as usize / 2;
        let limit = self.array_limit(length);
        let mut output = Vec::new();
        self.indentation += 2;
        for index in 0..limit {
            let (key, value) = self.pair(scope, entries, index, level)?;
            output.push(self.layout(
                scope,
                vec![key, value],
                "",
                ("[", "]"),
                Layout::ArrayExtras,
                level,
                None,
            )?);
        }
        self.indentation -= 2;
        self.finish_entries(&mut output, length - limit, false);
        Some(output)
    }

    fn pair(
        &mut self,
        scope: &mut Scope<'s, '_>,
        entries: v8::Local<'s, v8::Array>,
        index: usize,
        level: usize,
    ) -> Option<(String, String)> {
        let key = entries.get_index(scope, index as u32 * 2)?;
        let value = entries.get_index(scope, index as u32 * 2 + 1)?;
        Some((
            self.value(scope, key, level, false)?,
            self.value(scope, value, level, false)?,
        ))
    }

    fn finish_entries(&self, output: &mut Vec<String>, remaining: usize, weak: bool) {
        // Weak collections have no order, so sort them to keep the output stable.
        if weak && matches!(self.options.sorted, Sorted::No) {
            sort_utf16(output);
        }
        if remaining > 0 {
            output.push(remaining_items(remaining));
        }
    }

    fn namespace(
        &mut self,
        scope: &mut Scope<'s, '_>,
        namespace: Object<'s>,
        level: usize,
        keys: Vec<Name<'s>>,
    ) -> Option<Vec<String>> {
        let mut output = Vec::new();
        for key in keys {
            // A binding still in its temporal dead zone throws a ReferenceError when read.
            let descriptor = {
                v8::tc_scope!(let tc, scope);
                namespace.get_own_property_descriptor(tc, key)
            };
            output.push(match descriptor {
                Some(_) => self.property(
                    scope,
                    namespace,
                    level,
                    key,
                    Layout::Object,
                    None,
                    namespace,
                )?,
                None => format!(
                    "{}: {}",
                    self.key(scope, key, true)?,
                    self.special("<uninitialized>")
                ),
            });
        }
        Some(output)
    }

    /// Formats one own property. `receiver` is what getters see as `this`.
    #[allow(clippy::too_many_arguments)]
    fn property(
        &mut self,
        scope: &mut Scope<'s, '_>,
        object: Object<'s>,
        level: usize,
        key: Name<'s>,
        layout: Layout,
        descriptor: Option<Object<'s>>,
        receiver: Object<'s>,
    ) -> Option<String> {
        let descriptor = match descriptor {
            Some(descriptor) => Some(descriptor),
            None => own_descriptor(scope, object, key)?,
        };
        let Some(descriptor) = descriptor else {
            // The key vanished while a custom inspect function or getter ran.
            let undefined = self.stylize("undefined", Style::Undefined);
            return Some(match layout {
                Layout::ArrayItem => undefined,
                _ => format!("{}: {undefined}", self.key(scope, key, true)?),
            });
        };

        let mut separator = String::from(" ");
        let value = get(scope, descriptor, "value")?;
        let text = if !value.is_undefined() {
            let wide = self.options.compact == Compact::Full && layout == Layout::Object;
            let indent = if wide { 3 } else { 2 };
            self.indentation += indent;
            let text = self.value(scope, value, level, false)?;
            if wide && self.options.break_length < self.width(&text) as f64 {
                separator = format!("\n{}", " ".repeat(self.indentation));
            }
            self.indentation -= indent;
            text
        } else {
            let getter = get(scope, descriptor, "get")?;
            let has_setter = !get(scope, descriptor, "set")?.is_undefined();
            match v8::Local::<v8::Function>::try_from(getter) {
                Ok(getter) => self.getter(scope, getter, has_setter, receiver, level)?,
                Err(_) if has_setter => self.special("[Setter]"),
                Err(_) => self.stylize("undefined", Style::Undefined),
            }
        };
        if layout == Layout::ArrayItem {
            return Some(text);
        }
        let enumerable = get(scope, descriptor, "enumerable")?.is_true();
        let key = self.key(scope, key, enumerable)?;
        Some(format!("{key}:{separator}{text}"))
    }

    fn getter(
        &mut self,
        scope: &mut Scope<'s, '_>,
        getter: v8::Local<'s, v8::Function>,
        has_setter: bool,
        receiver: Object<'s>,
        level: usize,
    ) -> Option<String> {
        let label = if has_setter {
            "Getter/Setter"
        } else {
            "Getter"
        };
        let invoke = match self.options.getters {
            Getters::Hide => false,
            Getters::All => true,
            Getters::WithoutSetter => !has_setter,
            Getters::WithSetter => has_setter,
        };
        if !invoke {
            return Some(self.special(&format!("[{label}]")));
        }
        let result = {
            v8::tc_scope!(let tc, scope);
            match getter.call(tc, receiver.into(), &[]) {
                Some(value) => Ok(value),
                None => Err(tc.exception()?),
            }
        };
        let (open, close) = (self.special(&format!("[{label}:")), self.special("]"));
        let text = match result {
            Ok(value) if value.is_object() && !value.is_function() => {
                self.indentation += 2;
                let text = self.value(scope, value, level, false)?;
                self.indentation -= 2;
                return Some(format!("{} {text}", self.special(&format!("[{label}]"))));
            }
            Ok(value) => self.primitive(scope, value, self.options.colors)?,
            Err(error) => {
                let message = Object::try_from(error)
                    .ok()
                    .and_then(|error| get_quietly(scope, error, "message"))
                    .map_or_else(
                        || "undefined".to_string(),
                        |message| message.to_rust_string_lossy(scope),
                    );
                format!("<Inspection threw ({message})>")
            }
        };
        Some(format!("{open} {text}{close}"))
    }

    fn key(&self, scope: &mut Scope<'s, '_>, key: Name<'s>, enumerable: bool) -> Option<String> {
        if let Ok(symbol) = v8::Local::<v8::Symbol>::try_from(key) {
            let text = symbol_text(scope, symbol);
            let text = escape(&text.encode_utf16().collect::<Vec<_>>(), true);
            return Some(format!("[{}]", self.stylize(&text, Style::Symbol)));
        }
        let units = utf16(scope, v8::Local::<v8::String>::try_from(key).ok()?);
        let text = String::from_utf16_lossy(&units);
        Some(if text == "__proto__" {
            "['__proto__']".into()
        } else if !enumerable {
            format!("[{}]", escape(&units, true))
        } else if is_identifier(&text) {
            self.stylize(&text, Style::Name)
        } else {
            self.stylize(&quote(&units), Style::String)
        })
    }

    fn primitive(
        &self,
        scope: &mut Scope<'s, '_>,
        value: Value<'s>,
        colors: bool,
    ) -> Option<String> {
        let paint = |text: &str, style: Style| {
            if colors {
                style.paint(text)
            } else {
                text.to_string()
            }
        };
        if let Ok(string) = v8::Local::<v8::String>::try_from(value) {
            let mut units = utf16(scope, string);
            let mut trailer = String::new();
            if units.len() as f64 > self.options.max_string_length {
                let limit = self.options.max_string_length as usize;
                trailer = format!("... {}", count(units.len() - limit, "more character"));
                units.truncate(limit);
            }
            let available = self.options.break_length - self.indentation as f64 - 4.0;
            if self.options.compact != Compact::Full
                && units.len() > MIN_LINE_LENGTH
                && units.len() as f64 > available
            {
                let separator = format!(" +\n{}", " ".repeat(self.indentation + 2));
                let lines: Vec<String> = units
                    .split_inclusive(|unit| *unit == u16::from(b'\n'))
                    .map(|line| paint(&quote(line), Style::String))
                    .collect();
                return Some(lines.join(&separator) + &trailer);
            }
            return Some(paint(&quote(&units), Style::String) + &trailer);
        }
        let separator = self.options.numeric_separator;
        Some(if value.is_number() {
            paint(&number_text(scope, value, separator)?, Style::Number)
        } else if value.is_big_int() {
            paint(&bigint_text(scope, value, separator), Style::BigInt)
        } else if let Ok(symbol) = v8::Local::<v8::Symbol>::try_from(value) {
            paint(&symbol_text(scope, symbol), Style::Symbol)
        } else if value.is_boolean() {
            paint(&value.to_rust_string_lossy(scope), Style::Boolean)
        } else if value.is_null() {
            paint("null", Style::Null)
        } else if value.is_undefined() {
            paint("undefined", Style::Undefined)
        } else {
            // `getters` may hand a function here; Node prints its source.
            value.to_string(scope)?.to_rust_string_lossy(scope)
        })
    }

    fn width(&self, text: &str) -> usize {
        display_width(text, self.options.colors)
    }

    /// Joins formatted entries on one line when they fit, otherwise one per line.
    #[allow(clippy::too_many_arguments)]
    fn layout(
        &self,
        scope: &mut Scope<'s, '_>,
        mut output: Vec<String>,
        base: &str,
        (open, close): (&str, &str),
        layout: Layout,
        level: usize,
        value: Option<Object<'s>>,
    ) -> Option<String> {
        let indentation = " ".repeat(self.indentation);
        let Compact::Level(compact) = self.options.compact else {
            if self.fits_on_line(&output, 0, base) {
                let base = if base.is_empty() {
                    String::new()
                } else {
                    format!(" {base}")
                };
                return Some(format!("{open}{base} {} {close}", output.join(", ")));
            }
            let line = if base.is_empty() && open.len() == 1 {
                " ".to_string()
            } else if base.is_empty() {
                format!("\n{indentation}  ")
            } else {
                format!(" {base}\n{indentation}  ")
            };
            let entries = output.join(&format!(",\n{indentation}  "));
            return Some(format!("{open}{line}{entries} {close}"));
        };

        let base_prefix = if base.is_empty() {
            String::new()
        } else {
            format!("{base} ")
        };
        if compact >= 1.0 {
            let entries = output.len();
            if layout == Layout::ArrayExtras && entries > 6 {
                output = self.group_items(scope, output, compact, value)?;
            }
            // Only the innermost `compact` levels share a line, and grouped arrays never do.
            if self.current_depth as f64 - (level as f64) < compact && entries == output.len() {
                let start = output.len() + self.indentation + length(open) + length(base) + 10;
                if self.fits_on_line(&output, start, base) {
                    let joined = output.join(", ");
                    if !joined.contains('\n') {
                        return Some(format!("{base_prefix}{open} {joined} {close}"));
                    }
                }
            }
        }
        let entries = output.join(&format!(",\n{indentation}  "));
        Some(format!(
            "{base_prefix}{open}\n{indentation}  {entries}\n{indentation}{close}"
        ))
    }

    fn fits_on_line(&self, output: &[String], start: usize, base: &str) -> bool {
        let mut total = output.len() + start;
        if (total + output.len()) as f64 > self.options.break_length {
            return false;
        }
        for entry in output {
            total += if self.options.colors {
                length(&strip_colors(entry))
            } else {
                length(entry)
            };
            if total as f64 > self.options.break_length {
                return false;
            }
        }
        !base.contains('\n')
    }

    /// Arranges more than six array items in columns.
    fn group_items(
        &self,
        scope: &mut Scope<'s, '_>,
        output: Vec<String>,
        compact: f64,
        value: Option<Object<'s>>,
    ) -> Option<Vec<String>> {
        const SEPARATOR: usize = 2;
        // The "... n more items" line stays outside the grid.
        let has_more = self.options.max_array_length < output.len() as f64;
        let items = output.len() - usize::from(has_more);
        let widths: Vec<usize> = output[..items]
            .iter()
            .map(|item| self.width(item))
            .collect();
        let total: usize = widths.iter().map(|width| width + SEPARATOR).sum();
        let longest = widths.iter().copied().max().unwrap_or(0);
        let cell = longest + SEPARATOR;

        // Skip the grid when three cells do not fit or one item dwarfs the others.
        if (cell * 3 + self.indentation) as f64 >= self.options.break_length
            || !(total as f64 / cell as f64 > 5.0 || longest <= 6)
        {
            return Some(output);
        }
        let bias = (cell as f64 - total as f64 / output.len() as f64).sqrt();
        let biased = (cell as f64 - 3.0 - bias).max(1.0);
        // 2.5 approximates the height-to-width ratio of a character, aiming for a square.
        let columns = ((2.5 * biased * items as f64).sqrt() / biased + 0.5)
            .floor()
            .min(((self.options.break_length - self.indentation as f64) / cell as f64).floor())
            .min(compact * 4.0)
            .min(15.0) as usize;
        if columns <= 1 {
            return Some(output);
        }

        let column_widths: Vec<usize> = (0..columns)
            .map(|column| {
                let widest = widths.iter().skip(column).step_by(columns).max();
                widest.copied().unwrap_or(0) + SEPARATOR
            })
            .collect();
        let mut align_right = true;
        if let Some(value) = value {
            for index in 0..output.len() {
                let item = value.get_index(scope, index as u32)?;
                if !item.is_number() && !item.is_big_int() {
                    align_right = false;
                    break;
                }
            }
        }

        let mut lines = Vec::new();
        for start in (0..items).step_by(columns) {
            let end = (start + columns).min(items);
            let mut line = String::new();
            for index in start..end {
                let last = index == end - 1;
                let item = &output[index];
                let mut target = column_widths[index - start];
                let mut width = widths[index];
                if last {
                    target -= SEPARATOR;
                } else {
                    width += SEPARATOR;
                }
                let padding = " ".repeat(target.saturating_sub(width));
                if align_right {
                    line.push_str(&padding);
                }
                line.push_str(item);
                if !last {
                    line.push_str(", ");
                    if !align_right {
                        line.push_str(&padding);
                    }
                }
            }
            lines.push(line);
        }
        if has_more {
            lines.extend(output.into_iter().nth(items));
        }
        Some(lines)
    }
}

// ---------------------------------------------------------------------------------------------
// util.format
// ---------------------------------------------------------------------------------------------

/// `util.format(...args)`, which is also what `console.log(...args)` prints.
pub(crate) fn format_values<'s>(scope: &mut Scope<'s, '_>, args: &[Value<'s>]) -> Option<String> {
    // Plain strings are the common case and need no options.
    if let [only] = args {
        if only.is_string() {
            return Some(only.to_rust_string_lossy(scope));
        }
    }
    let options = InspectOptions::defaults(scope)?;
    format_with_options(scope, options, args)
}

fn format_with_options<'s>(
    scope: &mut Scope<'s, '_>,
    options: InspectOptions<'s>,
    args: &[Value<'s>],
) -> Option<String> {
    let mut output = String::new();
    let mut rest = args.iter().copied();
    let mut separate = false;

    if let Some(first) = args.first().filter(|first| first.is_string()) {
        rest.next();
        separate = true;
        let template = first.to_rust_string_lossy(scope);
        if args.len() == 1 {
            return Some(template);
        }
        let mut tail = template.as_str();
        while let Some(position) = tail.find('%') {
            let Some(specifier) = tail[position + 1..].chars().next() else {
                break;
            };
            let end = position + 1 + specifier.len_utf8();
            if specifier == '%' {
                output.push_str(&tail[..=position]);
            } else if "sjdOoifc".contains(specifier) && rest.len() > 0 {
                output.push_str(&tail[..position]);
                let value = rest.next()?;
                output.push_str(&substitute(scope, options, specifier, value)?);
            } else {
                output.push_str(&tail[..end]);
            }
            tail = &tail[end..];
        }
        output.push_str(tail);
    }

    for value in rest {
        if separate {
            output.push(' ');
        }
        separate = true;
        if value.is_string() {
            output.push_str(&value.to_rust_string_lossy(scope));
        } else {
            output.push_str(&inspect(scope, value, options)?);
        }
    }
    Some(output)
}

fn substitute<'s>(
    scope: &mut Scope<'s, '_>,
    mut options: InspectOptions<'s>,
    specifier: char,
    value: Value<'s>,
) -> Option<String> {
    let separator = options.numeric_separator;
    match specifier {
        's' => {
            if value.is_number() {
                number_text(scope, value, separator)
            } else if value.is_big_int() {
                Some(bigint_text(scope, value, separator))
            } else if let Ok(symbol) = v8::Local::<v8::Symbol>::try_from(value) {
                Some(symbol_text(scope, symbol))
            } else if value.is_object()
                && !value.is_function()
                && has_built_in_to_string(scope, value)?
            {
                options.compact = Compact::Level(3.0);
                options.colors = false;
                options.depth = Some(0.0);
                inspect(scope, value, options)
            } else {
                Some(value.to_string(scope)?.to_rust_string_lossy(scope))
            }
        }
        'd' | 'i' | 'f' => {
            if value.is_big_int() && specifier != 'f' {
                return Some(bigint_text(scope, value, separator));
            }
            let number = if value.is_symbol() {
                f64::NAN
            } else if specifier == 'd' {
                value.number_value(scope)?
            } else {
                let text = value.to_string(scope)?.to_rust_string_lossy(scope);
                if specifier == 'i' {
                    parse_int(&text)
                } else {
                    parse_float(&text)
                }
            };
            let number = v8::Number::new(scope, number).into();
            number_text(scope, number, separator)
        }
        'j' => json_text(scope, value),
        'O' => inspect(scope, value, options),
        'o' => {
            options.show_hidden = true;
            options.show_proxy = true;
            options.depth = Some(4.0);
            inspect(scope, value, options)
        }
        // `%c` takes CSS, which a terminal cannot show.
        _ => Some(String::new()),
    }
}

fn json_text<'s>(scope: &mut Scope<'s, '_>, value: Value<'s>) -> Option<String> {
    v8::tc_scope!(let tc, scope);
    if let Some(json) = v8::json::stringify(tc, value) {
        return Some(json.to_rust_string_lossy(tc));
    }
    let exception = tc.exception();
    let circular = exception.is_some_and(|error| {
        error.is_native_error()
            && error
                .to_rust_string_lossy(tc)
                .starts_with("TypeError: Converting circular structure to JSON")
    });
    if circular {
        return Some("[Circular]".into());
    }
    tc.rethrow();
    None
}

/// Whether `%s` should inspect the object because its `toString` is a built-in one.
fn has_built_in_to_string<'s>(scope: &mut Scope<'s, '_>, value: Value<'s>) -> Option<bool> {
    let mut object = Object::try_from(value).ok()?;
    while let Ok(proxy) = v8::Local::<v8::Proxy>::try_from(object) {
        if proxy.is_revoked() {
            return Some(true);
        }
        object = Object::try_from(proxy.get_target(scope)).ok()?;
    }
    let to_string: Name = v8::String::new(scope, "toString")?.into();
    let to_primitive: Name = v8::Symbol::get_to_primitive(scope).into();
    let mut names = Vec::new();
    for name in [to_string, to_primitive] {
        if object.get(scope, name.into())?.is_function() {
            names.push(name);
        }
    }
    let mut holder = Some(object);
    while let Some(current) = holder {
        for name in &names {
            if current.has_own_property(scope, *name)? {
                return Some(
                    current != object
                        && own_constructor(scope, current)?
                            .is_some_and(|(_, name)| BUILT_IN_OBJECTS.contains(&name.as_str())),
                );
            }
        }
        holder = prototype_of(scope, current)?;
    }
    Some(true)
}

fn parse_int(text: &str) -> f64 {
    let text = text.trim_start_matches(is_js_whitespace);
    let (sign, text) = match text.strip_prefix('-') {
        Some(text) => (-1.0, text),
        None => (1.0, text.strip_prefix('+').unwrap_or(text)),
    };
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    let (radix, text) = hex.map_or((10, text), |text| (16, text));
    let end = text
        .find(|digit: char| !digit.is_digit(radix))
        .unwrap_or(text.len());
    let digits = &text[..end];
    if digits.is_empty() {
        return f64::NAN;
    }
    sign * if radix == 10 {
        digits.parse().unwrap_or(f64::NAN)
    } else {
        digits.chars().fold(0.0, |total, digit| {
            total * 16.0 + f64::from(digit.to_digit(16).unwrap_or(0))
        })
    }
}

fn parse_float(text: &str) -> f64 {
    let text = text.trim_start_matches(is_js_whitespace);
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
    if unsigned.starts_with("Infinity") {
        return sign * f64::INFINITY;
    }
    let digits = |from: usize| {
        unsigned[from..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(unsigned.len() - from)
    };
    let integer = digits(0);
    let mut end = integer;
    let mut fraction = 0;
    if unsigned[end..].starts_with('.') {
        fraction = digits(end + 1);
        end += 1 + fraction;
    }
    if integer + fraction == 0 {
        return f64::NAN;
    }
    if unsigned[end..].starts_with(['e', 'E']) {
        let signed = unsigned[end + 1..].starts_with(['-', '+']);
        let start = end + 1 + usize::from(signed);
        let exponent = digits(start);
        if exponent > 0 {
            end = start + exponent;
        }
    }
    sign * unsigned[..end].parse().unwrap_or(f64::NAN)
}

fn is_js_whitespace(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

// ---------------------------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------------------------

/// JavaScript string length (UTF-16 code units), which Node's layout rules count in.
fn length(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

fn sort_utf16(entries: &mut [String]) {
    entries.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

fn count(number: usize, noun: &str) -> String {
    let plural = if number > 1 { "s" } else { "" };
    format!("{number} {noun}{plural}")
}

fn remaining_items(number: usize) -> String {
    format!("... {}", count(number, "more item"))
}

fn hex(bytes: &[u8], limit: usize) -> String {
    let bytes: Vec<String> = bytes
        .iter()
        .take(limit)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    bytes.join(" ")
}

fn is_identifier(text: &str) -> bool {
    !text.starts_with(|c: char| c.is_ascii_digit())
        && !text.is_empty()
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Parses a canonical array index (`"0"`, `"17"`, but not `"01"` or `4294967295`).
fn array_index(text: &str) -> Option<usize> {
    let canonical = text == "0" || !text.starts_with(['0', '+']);
    let index: u32 = text.parse().ok().filter(|_| canonical)?;
    (index != u32::MAX).then_some(index as usize)
}

/// Quotes a string, preferring the quote character that needs no escaping.
fn quote(units: &[u16]) -> String {
    let has = |c: char| units.contains(&(c as u16));
    let mark = if !has('\'') {
        '\''
    } else if !has('"') {
        '"'
    } else if !has('`')
        && !units
            .windows(2)
            .any(|w| w == [u16::from(b'$'), u16::from(b'{')])
    {
        '`'
    } else {
        '\''
    };
    format!("{mark}{}{mark}", escape(units, mark == '\''))
}

fn escape(units: &[u16], single_quote: bool) -> String {
    let mut result = String::with_capacity(units.len());
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok('\u{8}') => result.push_str("\\b"),
            Ok('\t') => result.push_str("\\t"),
            Ok('\n') => result.push_str("\\n"),
            Ok('\u{c}') => result.push_str("\\f"),
            Ok('\r') => result.push_str("\\r"),
            Ok('\\') => result.push_str("\\\\"),
            Ok('\'') if single_quote => result.push_str("\\'"),
            Ok(c) if c.is_control() => result.push_str(&format!("\\x{:02X}", c as u32)),
            Ok(c) => result.push(c),
            Err(lone) => result.push_str(&format!("\\u{:x}", lone.unpaired_surrogate())),
        }
    }
    result
}

fn strip_colors(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("\u{1b}[") {
        let sequence = &rest[start + 2..];
        let end = sequence
            .find(|c: char| !c.is_ascii_digit() && c != ';')
            .filter(|end| sequence[*end..].starts_with('m'));
        match end {
            Some(end) => {
                result.push_str(&rest[..start]);
                rest = &sequence[end + 1..];
            }
            None => {
                result.push_str(&rest[..start + 2]);
                rest = sequence;
            }
        }
    }
    result + rest
}

fn display_width(text: &str, colors: bool) -> usize {
    if colors {
        return display_width(&strip_colors(text), false);
    }
    text.chars()
        .map(|c| match c as u32 {
            0..=0x1f
            | 0x7f..=0x9f
            | 0x300..=0x36f
            | 0x200b..=0x200f
            | 0x20d0..=0x20ff
            | 0xfe00..=0xfe0f
            | 0xfe20..=0xfe2f
            | 0xe0100..=0xe01ef => 0,
            0x1100..=0x115f
            | 0x2329..=0x232a
            | 0x2e80..=0x303e
            | 0x3040..=0x3247
            | 0x3250..=0x4dbf
            | 0x4e00..=0xa4c6
            | 0xa960..=0xa97c
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe19
            | 0xfe30..=0xfe6b
            | 0xff01..=0xff60
            | 0xffe0..=0xffe6
            | 0x1b000..=0x1b001
            | 0x1f200..=0x1f251
            | 0x1f300..=0x1f64f
            | 0x1f680..=0x1f6ff
            | 0x1f900..=0x1f9ff
            | 0x20000..=0x3fffd => 2,
            _ => 1,
        })
        .sum()
}

/// Adds `_` every three digits, as `numericSeparator` asks for.
fn group_digits(digits: &str, from_end: bool) -> String {
    let offset = if from_end { digits.len() % 3 } else { 0 };
    let mut result = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && index % 3 == offset {
            result.push('_');
        }
        result.push(digit);
    }
    result
}

fn separate_digits(number: &str) -> String {
    if !number.ends_with(|c: char| c.is_ascii_digit()) || number.contains('e') {
        return number.to_string();
    }
    let (sign, number) = match number.strip_prefix('-') {
        Some(number) => ("-", number),
        None => ("", number),
    };
    let (integer, fraction) = number.split_once('.').unwrap_or((number, ""));
    let integer = group_digits(integer, true);
    if fraction.is_empty() {
        format!("{sign}{integer}")
    } else {
        format!("{sign}{integer}.{}", group_digits(fraction, false))
    }
}

fn iso_date(milliseconds: f64) -> String {
    if milliseconds.is_nan() {
        return "Invalid Date".into();
    }
    let milliseconds = milliseconds as i64;
    let days = milliseconds.div_euclid(86_400_000);
    let time = milliseconds.rem_euclid(86_400_000);
    // Civil date from days since 1970-01-01, counted in 400-year eras that start in March.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{}{:06}", if year < 0 { '-' } else { '+' }, year.abs())
    };
    format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        time / 3_600_000,
        time / 60_000 % 60,
        time / 1000 % 60,
        time % 1000
    )
}

/// `Constructor(size) [tag] `, with Node's wording for null prototypes.
fn prefix(constructor: Option<&str>, tag: &str, fallback: &str, size: &str) -> String {
    let Some(constructor) = constructor else {
        return if !tag.is_empty() && fallback != tag {
            format!("[{fallback}{size}: null prototype] [{tag}] ")
        } else {
            format!("[{fallback}{size}: null prototype] ")
        };
    };
    // A tag that is a whole word of the constructor name adds nothing.
    let redundant = tag.is_empty()
        || constructor.find(tag).is_some_and(|position| {
            constructor[position + tag.len()..]
                .chars()
                .next()
                .is_none_or(|next| next.to_lowercase().ne(std::iter::once(next)))
        });
    if redundant {
        format!("{constructor}{size} ")
    } else {
        format!("{constructor}{size} [{tag}] ")
    }
}

fn context_prefix<'s>(
    object: Object<'s>,
    constructor: Option<&str>,
    tag: &str,
    scope: &mut Scope<'s, '_>,
) -> String {
    let mut fallback = String::new();
    if constructor.is_none() {
        fallback = object.get_constructor_name().to_rust_string_lossy(scope);
        if fallback == tag {
            fallback = "Object".into();
        }
    }
    prefix(constructor, tag, &fallback, "")
}

/// Longest-first match of a run of more than three frames that also appears in the cause.
fn shared_frames(frames: &[String], cause: &[&str]) -> Option<(usize, usize)> {
    for offset in 0..frames.len().saturating_sub(3) {
        let Some(position) = cause.iter().position(|line| *line == frames[offset]) else {
            continue;
        };
        let length = frames[offset..]
            .iter()
            .zip(&cause[position..])
            .take_while(|(a, b)| a == *b)
            .count();
        if length > 3 {
            return Some((offset, length));
        }
    }
    None
}

/// Makes the first line of a stack name the real class when it differs from `error.name`.
fn improve_stack<'s>(
    scope: &mut Scope<'s, '_>,
    mut stack: String,
    constructor: Option<&str>,
    name: Option<Value<'s>>,
    tag: &str,
) -> String {
    let text = match name {
        Some(name) if name.is_symbol() => return stack,
        Some(name) => name.to_rust_string_lossy(scope),
        None => "Error".to_string(),
    };
    if name.is_some_and(|name| !name.is_string()) {
        let prefix = prefix(constructor, tag, "Error", "");
        stack = stack.replacen(&text, &format!("{text} [{}]", prefix.trim_end()), 1);
    }
    let ends_name = |rest: &str| rest.is_empty() || rest.starts_with([':', '\n']);
    let regular = text.ends_with("Error") && stack.strip_prefix(&text).is_some_and(ends_name);
    if constructor.is_some() && !regular {
        return stack;
    }

    let mut fallback = "Error".to_string();
    let mut skip = text.len();
    if constructor.is_none() {
        let word = leading_error_name(&stack);
        skip = word.len();
        if !word.is_empty() {
            fallback = word.to_string();
        }
    }
    let prefix = prefix(constructor, tag, &fallback, "");
    let prefix = prefix.trim_end();
    if text == prefix {
        return stack;
    }
    let rest = stack.get(skip..).unwrap_or_default();
    if !prefix.contains(&text) {
        format!("{prefix} [{text}]{rest}")
    } else if skip == 0 {
        format!("{prefix}: {stack}")
    } else {
        format!("{prefix}{rest}")
    }
}

/// The error name a stack starts with, or `""` when the first line does not look like one.
fn leading_error_name(stack: &str) -> &str {
    let end = stack
        .find(|c: char| !(c.is_ascii_alphanumeric() || "_ []()-".contains(c)))
        .unwrap_or(stack.len());
    let (word, rest) = stack.split_at(end);
    let titled = word.len() > 1 && word.starts_with(|c: char| c.is_ascii_uppercase());
    let framed = rest.starts_with(':') || rest.starts_with("\n    at");
    let bare =
        rest.is_empty() && word.ends_with("Error") && !word.contains([' ', '[', ']', '(', ')']);
    if (titled && framed) || bare {
        word
    } else {
        ""
    }
}

// ---------------------------------------------------------------------------------------------
// V8 helpers
// ---------------------------------------------------------------------------------------------

fn get<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>, key: &str) -> Option<Value<'s>> {
    let key = v8::String::new(scope, key)?;
    object.get(scope, key.into())
}

/// Reads a property that a throwing getter must not turn into an inspection failure.
fn get_quietly<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>, key: &str) -> Option<Value<'s>> {
    v8::tc_scope!(let tc, scope);
    get(tc, object, key)
}

fn set<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
    key: &str,
    value: Value<'s>,
) -> Option<()> {
    let key = v8::String::new(scope, key)?;
    object.set(scope, key.into(), value).map(|_| ())
}

fn has_own<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>, key: &str) -> Option<bool> {
    let key = v8::String::new(scope, key)?;
    object.has_own_property(scope, key.into())
}

fn prototype_of<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>) -> Option<Option<Object<'s>>> {
    Some(Object::try_from(object.get_prototype(scope)?).ok())
}

/// `None` for `null` and `undefined`, and NaN, none of which limit anything.
fn optional_number<'s>(scope: &mut Scope<'s, '_>, value: Value<'s>) -> Option<Option<f64>> {
    if value.is_null_or_undefined() {
        return Some(None);
    }
    let number = value.number_value(scope)?;
    Some((!number.is_nan()).then_some(number))
}

fn index_key<'s>(scope: &mut Scope<'s, '_>, index: usize) -> Option<Name<'s>> {
    Some(v8::String::new(scope, &index.to_string())?.into())
}

fn collect_keys<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
    property_filter: v8::PropertyFilter,
    index_filter: v8::IndexFilter,
) -> Option<Vec<Name<'s>>> {
    let names = object.get_property_names(
        scope,
        v8::GetPropertyNamesArgs {
            mode: v8::KeyCollectionMode::OwnOnly,
            property_filter,
            index_filter,
            key_conversion: v8::KeyConversionMode::ConvertToString,
        },
    )?;
    (0..names.length())
        .map(|index| Name::try_from(names.get_index(scope, index)?).ok())
        .collect()
}

fn property_filter(hidden: bool) -> v8::PropertyFilter {
    if hidden {
        v8::PropertyFilter::ALL_PROPERTIES
    } else {
        v8::PropertyFilter::ONLY_ENUMERABLE
    }
}

/// Own keys in specification order: indices, strings, then symbols.
fn own_keys<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
    hidden: bool,
) -> Option<Vec<Name<'s>>> {
    if object.is_module_namespace_object() && !hidden {
        // Checking enumerability throws while a binding is in its temporal dead zone.
        let keys = {
            v8::tc_scope!(let tc, scope);
            collect_keys(
                tc,
                object,
                property_filter(false),
                v8::IndexFilter::IncludeIndices,
            )
        };
        return match keys {
            Some(keys) => Some(keys),
            None => {
                let filter = v8::PropertyFilter::SKIP_SYMBOLS;
                collect_keys(scope, object, filter, v8::IndexFilter::IncludeIndices)
            }
        };
    }
    collect_keys(
        scope,
        object,
        property_filter(hidden),
        v8::IndexFilter::IncludeIndices,
    )
}

fn own_non_index_keys<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
    hidden: bool,
) -> Option<Vec<Name<'s>>> {
    collect_keys(
        scope,
        object,
        property_filter(hidden),
        v8::IndexFilter::SkipIndices,
    )
}

fn own_descriptor<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
    key: Name<'s>,
) -> Option<Option<Object<'s>>> {
    let descriptor = object.get_own_property_descriptor(scope, key)?;
    Some(Object::try_from(descriptor).ok())
}

/// The object's own `constructor` data property and its name, when it is a function.
fn own_constructor<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
) -> Option<Option<(Object<'s>, String)>> {
    let key = v8::String::new(scope, "constructor")?;
    let Some(descriptor) = own_descriptor(scope, object, key.into())? else {
        return Some(None);
    };
    let constructor = get(scope, descriptor, "value")?;
    if !constructor.is_function() {
        return Some(None);
    }
    let constructor = Object::try_from(constructor).ok()?;
    let name = get(scope, constructor, "name")?;
    let name = if name.is_symbol() {
        String::new()
    } else {
        name.to_string(scope)?.to_rust_string_lossy(scope)
    };
    Some(Some((constructor, name)))
}

/// `Foo.prototype` inherits nothing useful to a custom inspect function written for instances.
fn is_own_prototype<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>) -> Option<bool> {
    let Some((constructor, _)) = own_constructor(scope, object)? else {
        return Some(false);
    };
    Some(get(scope, constructor, "prototype")?.strict_equals(object.into()))
}

fn is_instance_of<'s>(scope: &mut Scope<'s, '_>, value: Value<'s>, class: Object<'s>) -> bool {
    v8::tc_scope!(let tc, scope);
    value.instance_of(tc, class).unwrap_or(false)
}

fn is_error<'s>(scope: &mut Scope<'s, '_>, value: Value<'s>) -> bool {
    if value.is_native_error() {
        return true;
    }
    if !value.is_object() {
        return false;
    }
    let global = scope.get_current_context().global(scope);
    match get_quietly(scope, global, "Error").map(Object::try_from) {
        Some(Ok(class)) if class.is_callable() => is_instance_of(scope, value, class),
        _ => false,
    }
}

fn to_string_tag<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
    show_hidden: bool,
) -> Option<String> {
    let symbol = v8::Symbol::get_to_string_tag(scope);
    let tag = object.get(scope, symbol.into())?;
    if !tag.is_string() {
        return Some(String::new());
    }
    // An own tag that is listed as a property anyway would be shown twice.
    if object.has_own_property(scope, symbol.into())? {
        let hidden = object
            .get_property_attributes(scope, symbol.into())?
            .is_dont_enum();
        if show_hidden || !hidden {
            return Some(String::new());
        }
    }
    Some(tag.to_rust_string_lossy(scope))
}

fn utf16(scope: &v8::Isolate, string: v8::Local<v8::String>) -> Vec<u16> {
    let mut units = vec![0; string.length()];
    string.write_v2(scope, 0, &mut units, v8::WriteFlags::default());
    units
}

fn symbol_text<'s>(scope: &mut Scope<'s, '_>, symbol: v8::Local<'s, v8::Symbol>) -> String {
    let description = symbol.description(scope);
    if description.is_undefined() {
        "Symbol()".into()
    } else {
        format!("Symbol({})", description.to_rust_string_lossy(scope))
    }
}

fn number_text<'s>(scope: &mut Scope<'s, '_>, value: Value<'s>, separator: bool) -> Option<String> {
    let number = value.number_value(scope)?;
    if number == 0.0 && number.is_sign_negative() {
        return Some("-0".into());
    }
    let text = value.to_rust_string_lossy(scope);
    Some(if separator {
        separate_digits(&text)
    } else {
        text
    })
}

fn bigint_text<'s>(scope: &mut Scope<'s, '_>, value: Value<'s>, separator: bool) -> String {
    let text = value.to_rust_string_lossy(scope);
    if separator {
        format!("{}n", separate_digits(&text))
    } else {
        format!("{text}n")
    }
}

fn array_length(array: Object) -> usize {
    v8::Local::<v8::Array>::try_from(array).map_or(0, |array| array.length() as usize)
}

fn typed_array_name(value: Value) -> &'static str {
    if value.is_uint8_array() {
        "Uint8Array"
    } else if value.is_uint8_clamped_array() {
        "Uint8ClampedArray"
    } else if value.is_int8_array() {
        "Int8Array"
    } else if value.is_uint16_array() {
        "Uint16Array"
    } else if value.is_int16_array() {
        "Int16Array"
    } else if value.is_uint32_array() {
        "Uint32Array"
    } else if value.is_int32_array() {
        "Int32Array"
    } else if value.is_float16_array() {
        "Float16Array"
    } else if value.is_float32_array() {
        "Float32Array"
    } else if value.is_float64_array() {
        "Float64Array"
    } else if value.is_big_int64_array() {
        "BigInt64Array"
    } else {
        "BigUint64Array"
    }
}

/// Amber's `Buffer` marks its prototype instead of defining `[util.inspect.custom]`.
fn is_buffer<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>) -> Option<bool> {
    Some(object.is_uint8_array() && get(scope, object, "_isBuffer")?.is_true())
}

fn view_bytes(view: Object) -> Vec<u8> {
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(view) else {
        return Vec::new();
    };
    let mut bytes = vec![0; view.byte_length()];
    view.copy_contents(&mut bytes);
    bytes
}

/// Contents of an `ArrayBuffer` or `SharedArrayBuffer`, or `None` once detached.
fn buffer_bytes(value: Value) -> Option<Vec<u8>> {
    let store = if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
        if buffer.was_detached() {
            return None;
        }
        buffer.get_backing_store()
    } else {
        v8::Local::<v8::SharedArrayBuffer>::try_from(value)
            .ok()?
            .get_backing_store()
    };
    Some(store.iter().map(std::cell::Cell::get).collect())
}

/// Reads `byteLength`, `buffer`, … from a view. A `DataView` over a detached buffer throws, so
/// fall back to what the buffer itself reports.
fn extra_property<'s>(
    scope: &mut Scope<'s, '_>,
    object: Object<'s>,
    key: &str,
) -> Option<Value<'s>> {
    if let Some(value) = get_quietly(scope, object, key) {
        return Some(value);
    }
    let buffer = get(scope, object, "buffer")?;
    get(scope, Object::try_from(buffer).ok()?, key)
}

fn boxed_kind(value: Value) -> Option<(&'static str, Style)> {
    Some(if value.is_number_object() {
        ("Number", Style::Number)
    } else if value.is_string_object() {
        ("String", Style::String)
    } else if value.is_boolean_object() {
        ("Boolean", Style::Boolean)
    } else if value.is_big_int_object() {
        ("BigInt", Style::BigInt)
    } else if value.is_symbol_object() {
        ("Symbol", Style::Symbol)
    } else {
        return None;
    })
}

/// Reads the primitive inside a wrapper without calling an overridden `valueOf`.
fn unbox<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>, kind: &str) -> Option<Value<'s>> {
    let sample: Value = match kind {
        "Number" => v8::Number::new(scope, 0.0).into(),
        "String" => v8::String::empty(scope).into(),
        "Boolean" => v8::Boolean::new(scope, false).into(),
        "BigInt" => v8::BigInt::new_from_i64(scope, 0).into(),
        _ => v8::Symbol::get_iterator(scope).into(),
    };
    let built_in = prototype_of(scope, sample.to_object(scope)?)??;
    let value_of = get(scope, built_in, "valueOf")?;
    v8::Local::<v8::Function>::try_from(value_of)
        .ok()?
        .call(scope, object.into(), &[])
}

/// `Error.prototype.toString`, falling back to `[object Error]` when user code makes it throw.
fn error_to_string<'s>(scope: &mut Scope<'s, '_>, error: Object<'s>) -> String {
    v8::tc_scope!(let tc, scope);
    let mut part = |key: &str, default: &str| -> Option<String> {
        let value = get(tc, error, key)?;
        if value.is_undefined() {
            Some(default.to_string())
        } else {
            Some(value.to_string(tc)?.to_rust_string_lossy(tc))
        }
    };
    match (part("name", "Error"), part("message", "")) {
        (Some(name), Some(message)) if message.is_empty() => name,
        (Some(name), Some(message)) if name.is_empty() => message,
        (Some(name), Some(message)) => format!("{name}: {message}"),
        _ => "[object Error]".into(),
    }
}

/// Tells `class` declarations from functions by their source text, as Node does.
fn is_class<'s>(scope: &mut Scope<'s, '_>, function: v8::Local<'s, v8::Function>) -> bool {
    let Some(source) = function_source(scope, function) else {
        return false;
    };
    let Some(rest) = source
        .strip_prefix("class")
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return false;
    };
    let Some(brace) = rest.find('{') else {
        return false;
    };
    if !rest[..brace].contains('(') {
        return true;
    }
    // `class A /* ( */ {` is a class, `class(…) {` cannot be one.
    let head = strip_comments(rest);
    head.starts_with(char::is_whitespace)
        && head
            .find('{')
            .is_some_and(|brace| !head[..brace].contains('('))
}

fn strip_comments(source: &str) -> String {
    let mut result = String::new();
    let mut rest = source;
    while let Some(start) = rest.find("//").into_iter().chain(rest.find("/*")).min() {
        let terminator = if rest[start..].starts_with("//") {
            "\n"
        } else {
            "*/"
        };
        let Some(end) = rest[start + 2..].find(terminator) else {
            break;
        };
        result.push_str(&rest[..start]);
        rest = &rest[start + 2 + end + terminator.len()..];
    }
    result + rest
}

fn function_source<'s>(
    scope: &mut Scope<'s, '_>,
    function: v8::Local<'s, v8::Function>,
) -> Option<String> {
    v8::tc_scope!(let tc, scope);
    // `inspect` is a plain native function, so its prototype is the real `Function.prototype`.
    let inspect = inspect_function(tc)?;
    let prototype = prototype_of(tc, inspect.into())??;
    let to_string = get(tc, prototype, "toString")?;
    let source =
        v8::Local::<v8::Function>::try_from(to_string)
            .ok()?
            .call(tc, function.into(), &[])?;
    Some(source.to_rust_string_lossy(tc))
}

// ---------------------------------------------------------------------------------------------
// JavaScript entry points
// ---------------------------------------------------------------------------------------------

fn custom_inspect_symbol<'s>(scope: &mut Scope<'s, '_>) -> Option<v8::Local<'s, v8::Symbol>> {
    let key = v8::String::new(scope, "nodejs.util.inspect.custom")?;
    Some(v8::Symbol::for_key(scope, key))
}

fn concealed_key_slot<'s>(scope: &mut Scope<'s, '_>) -> Option<v8::Local<'s, v8::Private>> {
    let name = v8::String::new(scope, "amber:inspect.concealed")?;
    Some(v8::Private::for_api(scope, Some(name)))
}

fn concealed_key<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>) -> Option<Name<'s>> {
    let slot = concealed_key_slot(scope)?;
    Name::try_from(object.get_private(scope, slot)?).ok()
}

/// Keeps one own property out of all inspection output, even with `showHidden`. Crypto objects
/// hold key material in ordinary properties; Node keeps it internal, so logging one must not
/// print the key.
pub(crate) fn conceal<'s>(scope: &mut Scope<'s, '_>, object: Object<'s>, key: &str) {
    if let (Some(slot), Some(key)) = (concealed_key_slot(scope), v8::String::new(scope, key)) {
        object.set_private(scope, slot, key.into());
    }
}

/// The context's `util.inspect`, created on first use so that contexts without `util` have it too.
pub(crate) fn inspect_function<'s>(
    scope: &mut Scope<'s, '_>,
) -> Option<v8::Local<'s, v8::Function>> {
    let name = v8::String::new(scope, "amber:util.inspect")?;
    let slot = v8::Private::for_api(scope, Some(name));
    let global = scope.get_current_context().global(scope);
    if let Some(Ok(existing)) = global.get_private(scope, slot).map(TryFrom::try_from) {
        return Some(existing);
    }
    let function = v8::Function::new(scope, inspect_callback)?;
    function.set_name(v8::String::new(scope, "inspect")?);
    let custom = custom_inspect_symbol(scope)?;
    set(scope, function.into(), "custom", custom.into())?;
    let defaults = v8::Object::new(scope);
    InspectOptions::NODE_DEFAULTS.write_to(scope, defaults)?;
    set(scope, function.into(), "defaultOptions", defaults.into())?;
    global.set_private(scope, slot, function.into())?;
    Some(function)
}

pub(crate) fn arguments<'s>(args: &v8::FunctionCallbackArguments<'s>) -> Vec<Value<'s>> {
    (0..args.length()).map(|index| args.get(index)).collect()
}

fn return_string(scope: &mut Scope, mut retval: v8::ReturnValue, text: Option<String>) {
    if let Some(text) = text.and_then(|text| v8::String::new(scope, &text)) {
        retval.set(text.into());
    }
}

/// `inspect(value, options)` and the legacy `inspect(value, showHidden, depth, colors)`.
fn inspect_callback<'s>(
    scope: &mut Scope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    retval: v8::ReturnValue,
) {
    let result = (|| {
        let mut options = InspectOptions::defaults(scope)?;
        if !args.get(2).is_undefined() {
            options.depth = optional_number(scope, args.get(2))?;
        }
        if !args.get(3).is_undefined() {
            options.colors = args.get(3).boolean_value(scope);
        }
        let second = args.get(1);
        if second.is_boolean() {
            options.show_hidden = second.is_true();
        } else if let Ok(source) = Object::try_from(second) {
            options.apply(scope, source)?;
        }
        inspect(scope, args.get(0), options)
    })();
    return_string(scope, retval, result);
}

pub(crate) fn format_callback<'s>(
    scope: &mut Scope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    if args.length() == 1 && args.get(0).is_string() {
        retval.set(args.get(0));
        return;
    }
    let result = format_values(scope, &arguments(&args));
    return_string(scope, retval, result);
}

pub(crate) fn format_with_options_callback<'s>(
    scope: &mut Scope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    retval: v8::ReturnValue,
) {
    let result = (|| {
        let Ok(source) = Object::try_from(args.get(0)) else {
            let message = "The \"inspectOptions\" argument must be of type object.";
            let message = v8::String::new(scope, message)?;
            let error = v8::Exception::type_error(scope, message);
            let code = v8::String::new(scope, "ERR_INVALID_ARG_TYPE")?;
            set(scope, Object::try_from(error).ok()?, "code", code.into())?;
            scope.throw_exception(error);
            return None;
        };
        let mut options = InspectOptions::defaults(scope)?;
        options.apply(scope, source)?;
        format_with_options(scope, options, &arguments(&args)[1..])
    })();
    return_string(scope, retval, result);
}

/// `console.dir(value, options)`: custom inspect functions are off unless asked for.
pub(crate) fn format_dir<'s>(
    scope: &mut Scope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
) -> Option<String> {
    let mut options = InspectOptions::defaults(scope)?;
    options.custom_inspect = false;
    if let Ok(source) = Object::try_from(args.get(1)) {
        options.apply(scope, source)?;
    }
    inspect(scope, args.get(0), options)
}

fn stylize_callback<'s>(
    scope: &mut Scope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    retval: v8::ReturnValue,
) {
    let result = (|| {
        let text = args.get(0).to_string(scope)?.to_rust_string_lossy(scope);
        if !args.data().is_true() {
            return Some(text);
        }
        let style = args.get(1).to_rust_string_lossy(scope);
        Some(Style::from_name(&style).paint(&text))
    })();
    return_string(scope, retval, result);
}
