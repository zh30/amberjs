//! Raw-pointer access for `amber:wasm`.
//!
//! JavaScript handles addresses as plain numbers, so every address is checked here before
//! it is used: it must lie inside a buffer that `ptr()` was called on and that is still
//! alive in this isolate. Under a sandbox or `--deny-run` nothing here runs at all.

use rusty_v8 as v8;
use std::collections::BTreeMap;
use std::ffi::c_void;

type Store = v8::SharedRef<v8::BackingStore>;
type CallbackResult<T> = Result<T, Failure>;

const PRUNE_MIN_REGIONS: usize = 64;
const PRUNE_MIN_BYTES: usize = 64 * 1024 * 1024;

/// How many `.data` links to follow to find the buffer behind a tensor-like object.
const MAX_DATA_DEPTH: usize = 4;

enum Failure {
    Error(String),
    Type(String),
    Range(String),
    /// V8 already has an exception pending, for example from a `valueOf` that threw.
    Pending,
}

type ExceptionBuilder =
    for<'s> fn(&v8::PinScope<'s, '_>, v8::Local<v8::String>) -> v8::Local<'s, v8::Value>;

impl Failure {
    fn throw(self, scope: &mut v8::PinScope) {
        let (message, build): (String, ExceptionBuilder) = match self {
            Failure::Error(message) => (message, v8::Exception::error),
            Failure::Type(message) => (message, v8::Exception::type_error),
            Failure::Range(message) => (message, v8::Exception::range_error),
            Failure::Pending => return,
        };
        let message = v8::String::new(scope, &message).unwrap();
        let exception = build(scope, message);
        scope.throw_exception(exception);
    }
}

/// One buffer whose address JavaScript has been given. The memory stays mapped while the
/// owner is reachable, even if the owner is detached or a wasm memory moves.
struct Region {
    owner: v8::Weak<v8::Object>,
    store: Store,
}

impl Region {
    fn contains(&self, address: usize, len: usize) -> bool {
        let Some(data) = self.store.data() else {
            return false;
        };
        // Read the length each time: a wasm memory can grow and a resizable buffer shrink.
        let base = data.as_ptr() as usize;
        match (address.checked_sub(base), address.checked_add(len)) {
            (Some(offset), Some(_)) => offset
                .checked_add(len)
                .is_some_and(|end| end <= self.store.byte_length()),
            _ => false,
        }
    }
}

#[derive(Default)]
struct RegionRegistry {
    by_base: BTreeMap<usize, Vec<Region>>,
    regions: usize,
    prune_at: usize,
    bytes_since_prune: usize,
}

impl RegionRegistry {
    fn insert(&mut self, base: usize, region: Region) {
        self.bytes_since_prune = self
            .bytes_since_prune
            .saturating_add(region.store.byte_length());
        self.by_base.entry(base).or_default().push(region);
        self.regions += 1;
        if self.regions >= self.prune_at.max(PRUNE_MIN_REGIONS)
            || self.bytes_since_prune >= PRUNE_MIN_BYTES
        {
            self.by_base.retain(|_, regions| {
                regions.retain(|region| !region.owner.is_empty());
                !regions.is_empty()
            });
            self.regions = self.by_base.values().map(Vec::len).sum();
            self.prune_at = self.regions * 2;
            self.bytes_since_prune = 0;
        }
    }

    fn find(&self, address: usize, len: usize) -> Option<&Region> {
        self.by_base
            .range(..=address)
            .rev()
            .flat_map(|(_, regions)| regions)
            .find(|region| !region.owner.is_empty() && region.contains(address, len))
    }
}

struct Target<'s> {
    owner: v8::Local<'s, v8::Object>,
    store: Store,
    offset: usize,
    len: usize,
}

impl Target<'_> {
    fn address(&self) -> usize {
        self.store
            .data()
            .map_or(0, |data| data.as_ptr() as usize + self.offset)
    }
}

fn buffer_target<'s>(value: v8::Local<'s, v8::Value>) -> Option<Target<'s>> {
    let store = if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
        buffer.get_backing_store()
    } else {
        v8::Local::<v8::SharedArrayBuffer>::try_from(value)
            .ok()?
            .get_backing_store()
    };
    Some(Target {
        owner: value.try_into().ok()?,
        len: store.byte_length(),
        store,
        offset: 0,
    })
}

/// Find the memory behind a buffer, a view, a `WebAssembly.Memory`, or a tensor.
fn resolve_target<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<v8::Value>,
    depth: usize,
) -> Option<Target<'s>> {
    let value = v8::Local::new(scope, value);
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        let offset = view.byte_offset();
        let len = view.byte_length();
        let buffer = view.buffer(scope)?;
        let target = buffer_target(buffer.into())?;
        return Some(Target {
            offset,
            len,
            ..target
        });
    }
    if let Some(target) = buffer_target(value) {
        return Some(target);
    }
    let object = v8::Local::<v8::Object>::try_from(value).ok()?;
    let key = v8::String::new(scope, "buffer").unwrap();
    if let Some(target) = object.get(scope, key.into()).and_then(buffer_target) {
        // The memory outlives the ArrayBuffer that currently exposes it.
        let owner = if value.is_wasm_memory_object() {
            object
        } else {
            target.owner
        };
        return Some(Target { owner, ..target });
    }
    if depth == MAX_DATA_DEPTH {
        return None;
    }
    let key = v8::String::new(scope, "data").unwrap();
    let data = object.get(scope, key.into())?;
    resolve_target(scope, data, depth + 1)
}

fn register(scope: &mut v8::PinScope, target: &Target) {
    let Some(data) = target.store.data() else {
        return;
    };
    let base = data.as_ptr() as usize;
    if scope.get_slot::<RegionRegistry>().is_none() {
        scope.set_slot(RegionRegistry::default());
    }
    let known = scope
        .get_slot::<RegionRegistry>()
        .and_then(|registry| registry.by_base.get(&base))
        .is_some_and(|regions| regions.iter().any(|region| region.owner == target.owner));
    if known {
        return;
    }
    let region = Region {
        owner: v8::Weak::new(scope, target.owner),
        store: target.store.clone(),
    };
    if let Some(registry) = scope.get_slot_mut::<RegionRegistry>() {
        registry.insert(base, region);
    }
}

/// The address of `value`, which the raw-memory functions accept from then on.
/// Returns 0 when there is no memory behind the value.
pub(crate) fn expose_address(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> usize {
    match resolve_target(scope, value, 0) {
        Some(target) => {
            register(scope, &target);
            target.address()
        }
        None => 0,
    }
}

fn check_range(
    scope: &v8::PinScope,
    name: &str,
    address: usize,
    len: usize,
) -> CallbackResult<Store> {
    scope
        .get_slot::<RegionRegistry>()
        .and_then(|registry| registry.find(address, len))
        .map(|region| region.store.clone())
        .ok_or_else(|| {
            Failure::Range(format!(
                "{name}: {len} byte(s) at 0x{address:x} are not inside a live buffer; \
                 call wasm.ptr() on the buffer and keep it referenced"
            ))
        })
}

fn address_arg(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> usize {
    if let Ok(value) = v8::Local::<v8::BigInt>::try_from(value) {
        value.u64_value().0 as usize
    } else if value.is_number() {
        value.integer_value(scope).unwrap_or(0) as usize
    } else {
        0
    }
}

fn length_arg(
    scope: &mut v8::PinScope,
    name: &str,
    value: v8::Local<v8::Value>,
) -> CallbackResult<usize> {
    let length = if let Ok(value) = v8::Local::<v8::BigInt>::try_from(value) {
        let (length, lossless) = value.i64_value();
        lossless.then_some(length)
    } else {
        Some(value.integer_value(scope).ok_or(Failure::Pending)?)
    };
    length
        .and_then(|length| usize::try_from(length).ok())
        .ok_or_else(|| Failure::Range(format!("{name}: invalid byte length or offset")))
}

fn string_result<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    bytes: &[u8],
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    v8::String::new(scope, &String::from_utf8_lossy(bytes))
        .map(Into::into)
        .ok_or_else(|| Failure::Range(format!("{name}: string is too long")))
}

unsafe extern "C" fn release_source_store(
    _data: *mut c_void,
    _byte_length: usize,
    source: *mut c_void,
) {
    drop(unsafe { Box::from_raw(source.cast::<Store>()) });
}

/// A buffer over existing memory. It holds the source store, so it cannot dangle.
fn alias<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    source: Store,
    address: usize,
    len: usize,
    shared: bool,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    if source.is_resizable_by_user_javascript() {
        // Shrinking the source would unmap pages that the alias still covers.
        return Err(Failure::Type(format!(
            "{name}: resizable buffers are not supported"
        )));
    }
    let data = address as *mut c_void;
    let source = Box::into_raw(Box::new(source)).cast::<c_void>();
    Ok(if shared {
        let store = unsafe {
            v8::SharedArrayBuffer::new_backing_store_from_ptr(
                data,
                len,
                release_source_store,
                source,
            )
        };
        v8::SharedArrayBuffer::with_backing_store(scope, &store.make_shared()).into()
    } else {
        let store = unsafe {
            v8::ArrayBuffer::new_backing_store_from_ptr(data, len, release_source_store, source)
        };
        v8::ArrayBuffer::with_backing_store(scope, &store.make_shared()).into()
    })
}

fn require_args(
    args: &v8::FunctionCallbackArguments,
    count: i32,
    message: &str,
) -> CallbackResult<()> {
    if args.length() < count {
        return Err(Failure::Type(message.to_string()));
    }
    Ok(())
}

fn non_null(name: &str, address: usize) -> CallbackResult<usize> {
    if address == 0 {
        return Err(Failure::Error(format!("{name}: null pointer provided")));
    }
    Ok(address)
}

fn ptr<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    let value = args.get(0);
    let mut address = if value.is_big_int() || value.is_number() {
        address_arg(scope, value)
    } else {
        expose_address(scope, value)
    };
    if address == 0 {
        if let Ok(object) = v8::Local::<v8::Object>::try_from(value) {
            // Buffers have a `ptr` getter that ends up here again.
            if !value.is_array_buffer()
                && !value.is_shared_array_buffer()
                && !value.is_array_buffer_view()
                && !value.is_wasm_memory_object()
            {
                let key = v8::String::new(scope, "ptr").unwrap();
                let pointer = object.get(scope, key.into()).ok_or(Failure::Pending)?;
                address = address_arg(scope, pointer);
            }
        }
    }
    Ok(v8::BigInt::new_from_u64(scope, address as u64).into())
}

fn copy_memory<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    require_args(
        args,
        3,
        "copyMemory requires 3 arguments (srcPtr, dstPtr, length)",
    )?;
    let len = length_arg(scope, "copyMemory", args.get(2))?;
    let src = address_arg(scope, args.get(0));
    let dst = address_arg(scope, args.get(1));
    let src = non_null("copyMemory", src)?;
    let dst = non_null("copyMemory", dst)?;
    let _src_store = check_range(scope, "copyMemory", src, len)?;
    let _dst_store = check_range(scope, "copyMemory", dst, len)?;
    unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, len) };
    Ok(v8::Boolean::new(scope, true).into())
}

fn fill_memory<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    require_args(
        args,
        3,
        "fillMemory requires 3 arguments (ptr, value, length)",
    )?;
    let value = args.get(1).integer_value(scope).ok_or(Failure::Pending)? as u8;
    let len = length_arg(scope, "fillMemory", args.get(2))?;
    let address = address_arg(scope, args.get(0));
    let address = non_null("fillMemory", address)?;
    let _store = check_range(scope, "fillMemory", address, len)?;
    unsafe { std::ptr::write_bytes(address as *mut u8, value, len) };
    Ok(v8::Boolean::new(scope, true).into())
}

fn compare_memory<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    require_args(
        args,
        3,
        "compareMemory requires 3 arguments (ptr1, ptr2, length)",
    )?;
    let len = length_arg(scope, "compareMemory", args.get(2))?;
    let left = address_arg(scope, args.get(0));
    let right = address_arg(scope, args.get(1));
    let left = non_null("compareMemory", left)?;
    let right = non_null("compareMemory", right)?;
    let _left_store = check_range(scope, "compareMemory", left, len)?;
    let _right_store = check_range(scope, "compareMemory", right, len)?;
    let order = unsafe { libc::memcmp(left as *const c_void, right as *const c_void, len) };
    Ok(v8::Integer::new(scope, order).into())
}

fn scalar_size(kind: &str) -> Option<usize> {
    match kind {
        "u8" | "i8" => Some(1),
        "u16" | "i16" => Some(2),
        "u32" | "i32" | "f32" => Some(4),
        "u64" | "i64" | "f64" => Some(8),
        _ => None,
    }
}

fn kind_arg(scope: &mut v8::PinScope, args: &v8::FunctionCallbackArguments, index: i32) -> String {
    if args.length() > index {
        args.get(index).to_rust_string_lossy(scope)
    } else {
        "u8".to_string()
    }
}

fn read<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    let kind = kind_arg(scope, args, 1);
    let address = address_arg(scope, args.get(0));
    let (false, Some(size)) = (address == 0, scalar_size(&kind)) else {
        return Ok(v8::null(scope).into());
    };
    let _store = check_range(scope, "read", address, size)?;
    macro_rules! load {
        ($ty:ty) => {
            unsafe { (address as *const $ty).read_unaligned() }
        };
    }
    Ok(match kind.as_str() {
        "u8" => v8::Integer::new(scope, load!(u8).into()).into(),
        "i8" => v8::Integer::new(scope, load!(i8).into()).into(),
        "u16" => v8::Integer::new(scope, load!(u16).into()).into(),
        "i16" => v8::Integer::new(scope, load!(i16).into()).into(),
        "u32" => v8::Number::new(scope, load!(u32).into()).into(),
        "i32" => v8::Integer::new(scope, load!(i32)).into(),
        "f32" => v8::Number::new(scope, load!(f32).into()).into(),
        "u64" => v8::BigInt::new_from_u64(scope, load!(u64)).into(),
        "i64" => v8::BigInt::new_from_i64(scope, load!(i64)).into(),
        _ => v8::Number::new(scope, load!(f64)).into(),
    })
}

fn write<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    let kind = kind_arg(scope, args, 2);
    let address = address_arg(scope, args.get(0));
    let (false, Some(size)) = (address == 0, scalar_size(&kind)) else {
        return Ok(v8::Boolean::new(scope, false).into());
    };
    // Convert before the range check: `valueOf` can run code that changes the memory.
    let value = args.get(1);
    let mut bytes = [0u8; 8];
    match kind.as_str() {
        "f32" => {
            let value = value.number_value(scope).ok_or(Failure::Pending)? as f32;
            bytes[..size].copy_from_slice(&value.to_ne_bytes());
        }
        "f64" => {
            let value = value.number_value(scope).ok_or(Failure::Pending)?;
            bytes[..size].copy_from_slice(&value.to_ne_bytes());
        }
        "u32" => {
            let value = value.number_value(scope).ok_or(Failure::Pending)? as u32;
            bytes[..size].copy_from_slice(&value.to_ne_bytes());
        }
        "u64" | "i64" => {
            let value = match v8::Local::<v8::BigInt>::try_from(value) {
                Ok(value) => value.u64_value().0,
                Err(_) => value.integer_value(scope).ok_or(Failure::Pending)? as u64,
            };
            bytes = value.to_ne_bytes();
        }
        "u16" | "i16" => {
            let value = value.integer_value(scope).ok_or(Failure::Pending)? as u16;
            bytes[..size].copy_from_slice(&value.to_ne_bytes());
        }
        "i32" => {
            let value = value.integer_value(scope).ok_or(Failure::Pending)? as i32;
            bytes[..size].copy_from_slice(&value.to_ne_bytes());
        }
        _ => bytes[0] = value.integer_value(scope).ok_or(Failure::Pending)? as u8,
    }
    let _store = check_range(scope, "write", address, size)?;
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), address as *mut u8, size) };
    Ok(v8::Boolean::new(scope, true).into())
}

fn read_cstring<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    let address = address_arg(scope, args.get(0));
    if address == 0 {
        return Ok(v8::null(scope).into());
    }
    let store = check_range(scope, "readCString", address, 1)?;
    let base = store.data().map_or(address, |data| data.as_ptr() as usize);
    let bytes: Vec<u8> = store[address - base..]
        .iter()
        .map(std::cell::Cell::get)
        .take_while(|byte| *byte != 0)
        .collect();
    if address - base + bytes.len() == store.byte_length() {
        return Err(Failure::Range(
            "readCString: no NUL terminator before the end of the buffer".to_string(),
        ));
    }
    string_result(scope, "readCString", &bytes)
}

fn read_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    let len = length_arg(scope, "readString", args.get(1))?;
    let address = address_arg(scope, args.get(0));
    if address == 0 {
        return Ok(v8::null(scope).into());
    }
    let _store = check_range(scope, "readString", address, len)?;
    let bytes = unsafe { std::slice::from_raw_parts(address as *const u8, len) }.to_vec();
    string_result(scope, "readString", &bytes)
}

fn write_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    let text = args.get(1).to_rust_string_lossy(scope);
    let address = address_arg(scope, args.get(0));
    if address == 0 {
        return Ok(v8::Integer::new(scope, 0).into());
    }
    let _store = check_range(scope, "writeString", address, text.len())?;
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), address as *mut u8, text.len()) };
    Ok(v8::Number::new(scope, text.len() as f64).into())
}

fn create_buffer_from_pointer<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    const NAME: &str = "createBufferFromPointer";
    require_args(
        args,
        2,
        "createBufferFromPointer requires 2 arguments (ptr, byteLength)",
    )?;
    let len = length_arg(scope, NAME, args.get(1))?;
    let address = address_arg(scope, args.get(0));
    let address = non_null(NAME, address)?;
    let shared = args.get(2).boolean_value(scope);
    let store = check_range(scope, NAME, address, len)?;
    alias(scope, NAME, store, address, len, shared)
}

fn slice_zero_copy<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> CallbackResult<v8::Local<'s, v8::Value>> {
    const NAME: &str = "sliceZeroCopy";
    require_args(
        args,
        1,
        "sliceZeroCopy requires at least 1 argument (target)",
    )?;
    let offset = length_arg(scope, NAME, args.get(1))?;
    let len = if args.get(2).is_null_or_undefined() {
        None
    } else {
        Some(length_arg(scope, NAME, args.get(2))?)
    };
    let value = args.get(0);
    let out_of_bounds = || Failure::Range(format!("{NAME}: range is outside the target"));

    if value.is_big_int() || value.is_number() {
        let base = address_arg(scope, value);
        let address = non_null(NAME, base)?
            .checked_add(offset)
            .ok_or_else(out_of_bounds)?;
        let len = len.unwrap_or(0);
        let store = check_range(scope, NAME, address, len)?;
        let shared = store.is_shared();
        return alias(scope, NAME, store, address, len, shared);
    }

    let target = resolve_target(scope, value, 0)
        .filter(|target| target.address() != 0)
        .ok_or_else(|| Failure::Error(format!("{NAME}: target has invalid null pointer")))?;
    let available = target.len.checked_sub(offset).ok_or_else(out_of_bounds)?;
    let len = len.unwrap_or(available);
    if len > available {
        return Err(out_of_bounds());
    }
    let address = target.address() + offset;
    let shared = target.store.is_shared();
    alias(scope, NAME, target.store, address, len, shared)
}

/// Add the raw-pointer functions to the native binding object.
pub(super) fn install(scope: &mut v8::PinScope, native: v8::Local<v8::Object>) {
    macro_rules! install {
        ($($name:literal => $implementation:ident),+ $(,)?) => {$(
            let function = v8::Function::new(
                scope,
                |scope: &mut v8::PinScope,
                 args: v8::FunctionCallbackArguments,
                 mut rv: v8::ReturnValue| {
                    let result = crate::permissions::check_raw_memory()
                        .map_err(|error| Failure::Error(error.to_string()))
                        .and_then(|()| $implementation(scope, &args));
                    match result {
                        Ok(value) => rv.set(value),
                        Err(failure) => failure.throw(scope),
                    }
                },
            )
            .unwrap();
            let key = v8::String::new(scope, $name).unwrap();
            native.set(scope, key.into(), function.into());
        )+};
    }
    install! {
        "ptr" => ptr,
        "copyMemory" => copy_memory,
        "fillMemory" => fill_memory,
        "compareMemory" => compare_memory,
        "read" => read,
        "write" => write,
        "readCString" => read_cstring,
        "readString" => read_string,
        "writeString" => write_string,
        "createBufferFromPointer" => create_buffer_from_pointer,
        "sliceZeroCopy" => slice_zero_copy,
    }
}
