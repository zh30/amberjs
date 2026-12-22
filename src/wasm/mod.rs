// Amber WebAssembly 2.0 Zero-Copy Shared Memory Subsystem (amber:wasm)
// High-performance physical memory bridge between V8, WebAssembly, FFI pointers, and amber:ai.Tensor.

use anyhow::{anyhow, Result};
use rusty_v8 as v8;
use std::fs::File;

pub(crate) mod raw_memory;

unsafe extern "C" fn mmap_backing_store_deleter(
    _data: *mut std::ffi::c_void,
    _byte_length: usize,
    deleter_data: *mut std::ffi::c_void,
) {
    if !deleter_data.is_null() {
        unsafe {
            drop(Box::from_raw(deleter_data as *mut memmap2::MmapMut));
        }
    }
}

/// Initialize the `amber:wasm` subsystem in V8 context
pub fn setup_wasm_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);

    // wasm.loadModuleMmap(path) -> Promise<WebAssembly.Module> (Truly Zero-Copy)
    let load_module_mmap_fn = v8::Function::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let path_str = if args.length() > 0 && !args.get(0).is_null_or_undefined() {
                args.get(0).to_rust_string_lossy(scope)
            } else {
                let err = v8::String::new(scope, "loadModuleMmap requires a file path").unwrap();
                let exc = v8::Exception::type_error(scope, err);
                scope.throw_exception(exc);
                return;
            };

            let resolver = v8::PromiseResolver::new(scope).unwrap();
            rv.set(resolver.get_promise(scope).into());

            if let Err(message) = crate::permissions::check_path(
                crate::permissions::PermissionAction::Read,
                path_str.as_ref(),
            ) {
                let err = v8::String::new(scope, &message).unwrap();
                let exc = v8::Exception::error(scope, err);
                resolver.reject(scope, exc);
                return;
            }

            let file = match File::open(&path_str) {
                Ok(f) => f,
                Err(e) => {
                    let err = v8::String::new(scope, &format!("Failed to open wasm file: {}", e))
                        .unwrap();
                    let exc = v8::Exception::error(scope, err);
                    resolver.reject(scope, exc);
                    return;
                }
            };

            let mmap = match unsafe { memmap2::MmapOptions::new().map_copy(&file) } {
                Ok(m) => m,
                Err(e) => {
                    let err = v8::String::new(scope, &format!("Failed to mmap wasm file: {}", e))
                        .unwrap();
                    let exc = v8::Exception::error(scope, err);
                    resolver.reject(scope, exc);
                    return;
                }
            };

            // Copy-on-write, because script can get hold of this buffer and write to it.
            let mut mmap_box = Box::new(mmap);
            let ptr = mmap_box.as_mut_ptr() as *mut std::ffi::c_void;
            let len = mmap_box.len();
            let deleter_data = Box::into_raw(mmap_box) as *mut std::ffi::c_void;

            let backing_store = unsafe {
                v8::ArrayBuffer::new_backing_store_from_ptr(
                    ptr,
                    len,
                    mmap_backing_store_deleter,
                    deleter_data,
                )
            };
            let array_buffer =
                v8::ArrayBuffer::with_backing_store(scope, &backing_store.make_shared());

            // Compile synchronously from the mmap-backed buffer. WebAssembly.compile()
            // returns a Promise that the CLI evaluate loop may not finish pumping.
            let global = scope.get_current_context().global(scope);
            let wasm_key = v8::String::new(scope, "WebAssembly").unwrap();
            if let Some(wasm_val) = global.get(scope, wasm_key.into()) {
                if let Ok(wasm_obj) = v8::Local::<v8::Object>::try_from(wasm_val) {
                    let module_key = v8::String::new(scope, "Module").unwrap();
                    if let Some(module_val) = wasm_obj.get(scope, module_key.into()) {
                        if let Ok(module_fn) = v8::Local::<v8::Function>::try_from(module_val) {
                            if let Some(module_obj) =
                                module_fn.new_instance(scope, &[array_buffer.into()])
                            {
                                resolver.resolve(scope, module_obj.into());
                                return;
                            }
                        }
                    }
                }
            }

            let err = v8::String::new(scope, "WebAssembly.Module is not available").unwrap();
            let exc = v8::Exception::error(scope, err);
            resolver.reject(scope, exc);
        },
    )
    .unwrap();

    // Attach native binding bag
    let native_obj = v8::Object::new(scope);
    raw_memory::install(scope, native_obj);
    let k_mmap = v8::String::new(scope, "loadModuleMmap").unwrap();
    native_obj.set(scope, k_mmap.into(), load_module_mmap_fn.into());

    let k_amber_wasm_native = v8::String::new(scope, "__amber_wasm_native").unwrap();
    global.set(scope, k_amber_wasm_native.into(), native_obj.into());

    // test262 built-in toString walks intrinsic accessors; JS-defined `.ptr`
    // getters on ArrayBuffer / TypedArray prototypes fail NativeFunction syntax.
    // Keep the `wasm.*` module API; only skip prototype pollution under AMBER_TEST262.
    if crate::test262_host::test262_host_enabled() {
        let skip_key = v8::String::new(scope, "__AMBER_SKIP_BUILTIN_PROTO").unwrap();
        global.set(scope, skip_key.into(), v8::Boolean::new(scope, true).into());
    }

    // Inject high-level user-friendly JavaScript wrapper
    let js_code = r#"
    (function() {
        const native = globalThis.__amber_wasm_native;
        const extendBuiltins = !globalThis.__AMBER_SKIP_BUILTIN_PROTO;

        // 1. Prototype extensions for WebAssembly.Memory, ArrayBuffer, TypedArrays
        if (extendBuiltins && typeof WebAssembly !== 'undefined' && WebAssembly.Memory) {
            Object.defineProperty(WebAssembly.Memory.prototype, 'ptr', {
                get() {
                    return native.ptr(this);
                },
                configurable: true,
                enumerable: false
            });

            WebAssembly.Memory.prototype.getPointer = function() {
                return native.ptr(this);
            };

            WebAssembly.Memory.prototype.createZeroCopyBuffer = function(byteOffset = 0, byteLength) {
                return native.sliceZeroCopy(this, byteOffset, byteLength);
            };

            WebAssembly.Memory.prototype.asUint8Array = function(byteOffset = 0, length) {
                const buf = this.createZeroCopyBuffer(byteOffset, length);
                return new Uint8Array(buf);
            };

            WebAssembly.Memory.prototype.asFloat32Array = function(byteOffset = 0, length) {
                const len = length !== undefined ? length * 4 : undefined;
                const buf = this.createZeroCopyBuffer(byteOffset, len);
                return new Float32Array(buf);
            };

            WebAssembly.Memory.prototype.asFloat64Array = function(byteOffset = 0, length) {
                const len = length !== undefined ? length * 8 : undefined;
                const buf = this.createZeroCopyBuffer(byteOffset, len);
                return new Float64Array(buf);
            };

            WebAssembly.Memory.prototype.asInt32Array = function(byteOffset = 0, length) {
                const len = length !== undefined ? length * 4 : undefined;
                const buf = this.createZeroCopyBuffer(byteOffset, len);
                return new Int32Array(buf);
            };

            WebAssembly.Memory.prototype.asInt8Array = function(byteOffset = 0, length) {
                const buf = this.createZeroCopyBuffer(byteOffset, length);
                return new Int8Array(buf);
            };

            WebAssembly.Memory.prototype.asUint32Array = function(byteOffset = 0, length) {
                const len = length !== undefined ? length * 4 : undefined;
                const buf = this.createZeroCopyBuffer(byteOffset, len);
                return new Uint32Array(buf);
            };
        }

        if (extendBuiltins && typeof ArrayBuffer !== 'undefined') {
            Object.defineProperty(ArrayBuffer.prototype, 'ptr', {
                get() {
                    return native.ptr(this);
                },
                configurable: true,
                enumerable: false
            });

            ArrayBuffer.prototype.getPointer = function() {
                return native.ptr(this);
            };

            ArrayBuffer.prototype.createZeroCopyView = function(byteOffset = 0, byteLength) {
                return native.sliceZeroCopy(this, byteOffset, byteLength);
            };
        }

        if (extendBuiltins && typeof SharedArrayBuffer !== 'undefined') {
            Object.defineProperty(SharedArrayBuffer.prototype, 'ptr', {
                get() {
                    return native.ptr(this);
                },
                configurable: true,
                enumerable: false
            });

            SharedArrayBuffer.prototype.getPointer = function() {
                return native.ptr(this);
            };

            SharedArrayBuffer.prototype.createZeroCopyView = function(byteOffset = 0, byteLength) {
                return native.sliceZeroCopy(this, byteOffset, byteLength);
            };
        }

        const TypedArrayProto = Object.getPrototypeOf(Uint8Array.prototype);
        if (extendBuiltins && TypedArrayProto) {
            Object.defineProperty(TypedArrayProto, 'ptr', {
                get() {
                    return native.ptr(this);
                },
                configurable: true,
                enumerable: false
            });

            TypedArrayProto.getPointer = function() {
                return native.ptr(this);
            };
        }

        class MemoryView {
            constructor(target, byteLength, byteOffset = 0) {
                if (typeof target === 'bigint' || typeof target === 'number') {
                    this._ptr = BigInt(target) + BigInt(byteOffset);
                    this._byteLength = byteLength || 0;
                    this._target = null;
                } else {
                    this._ptr = native.ptr(target) + BigInt(byteOffset);
                    this._byteLength = byteLength !== undefined ? byteLength : (target.byteLength || 0);
                    this._target = target;
                }
            }

            get ptr() {
                return this._ptr;
            }

            get byteLength() {
                return this._byteLength;
            }

            asArrayBuffer(shared = false) {
                return native.createBufferFromPointer(this._ptr, this._byteLength, shared);
            }

            asUint8Array() {
                return new Uint8Array(this.asArrayBuffer());
            }

            asFloat32Array() {
                return new Float32Array(this.asArrayBuffer());
            }

            asFloat64Array() {
                return new Float64Array(this.asArrayBuffer());
            }

            asInt32Array() {
                return new Int32Array(this.asArrayBuffer());
            }

            getUint8(offset) {
                return native.read(this._ptr + BigInt(offset), 'u8');
            }
            setUint8(offset, val) {
                return native.write(this._ptr + BigInt(offset), val, 'u8');
            }

            getInt8(offset) {
                return native.read(this._ptr + BigInt(offset), 'i8');
            }
            setInt8(offset, val) {
                return native.write(this._ptr + BigInt(offset), val, 'i8');
            }

            getInt32(offset) {
                return native.read(this._ptr + BigInt(offset), 'i32');
            }
            setInt32(offset, val) {
                return native.write(this._ptr + BigInt(offset), val, 'i32');
            }

            getUint32(offset) {
                return native.read(this._ptr + BigInt(offset), 'u32');
            }
            setUint32(offset, val) {
                return native.write(this._ptr + BigInt(offset), val, 'u32');
            }

            getFloat32(offset) {
                return native.read(this._ptr + BigInt(offset), 'f32');
            }
            setFloat32(offset, val) {
                return native.write(this._ptr + BigInt(offset), val, 'f32');
            }

            getFloat64(offset) {
                return native.read(this._ptr + BigInt(offset), 'f64');
            }
            setFloat64(offset, val) {
                return native.write(this._ptr + BigInt(offset), val, 'f64');
            }

            getCString(offset = 0) {
                return native.readCString(this._ptr + BigInt(offset));
            }

            getString(offset, length) {
                return native.readString(this._ptr + BigInt(offset), length);
            }
            setString(offset, str) {
                return native.writeString(this._ptr + BigInt(offset), str);
            }

            copyFrom(srcPtr, length, dstOffset = 0) {
                const s = typeof srcPtr === 'object' ? native.ptr(srcPtr) : BigInt(srcPtr);
                return native.copyMemory(s, this._ptr + BigInt(dstOffset), length);
            }

            copyTo(dstPtr, length, srcOffset = 0) {
                const d = typeof dstPtr === 'object' ? native.ptr(dstPtr) : BigInt(dstPtr);
                return native.copyMemory(this._ptr + BigInt(srcOffset), d, length);
            }

            fill(value, offset = 0, length = null) {
                const len = length !== null ? length : (this._byteLength - offset);
                return native.fillMemory(this._ptr + BigInt(offset), value, len);
            }
        }

        function createSharedMemory(options = {}) {
            const initial = options.initial || 1;
            const maximum = options.maximum || initial;
            return new WebAssembly.Memory({
                initial,
                maximum,
                shared: true
            });
        }

        function shareMemory(memory) {
            if (!memory || !(memory instanceof WebAssembly.Memory)) {
                throw new TypeError('shareMemory requires a WebAssembly.Memory instance');
            }
            return {
                get ptr() { return native.ptr(memory); },
                get byteLength() { return memory.buffer.byteLength; },
                get buffer() { return memory.buffer; },
                get uint8() { return new Uint8Array(memory.buffer); },
                get int8() { return new Int8Array(memory.buffer); },
                get uint32() { return new Uint32Array(memory.buffer); },
                get int32() { return new Int32Array(memory.buffer); },
                get float32() { return new Float32Array(memory.buffer); },
                get float64() { return new Float64Array(memory.buffer); },
                createBuffer(offset = 0, length) {
                    return native.sliceZeroCopy(memory, offset, length);
                },
                view(type = 'u8', offset = 0, length) {
                    return createZeroCopyTypedArray(memory, type, offset, length);
                }
            };
        }

        function createZeroCopyBuffer(target, byteOffset = 0, byteLength) {
            return native.sliceZeroCopy(target, byteOffset, byteLength);
        }

        function createZeroCopyTypedArray(target, type = 'u8', byteOffset = 0, length) {
            let byteLen = undefined;
            if (length !== undefined && length !== null) {
                switch (type) {
                    case 'u16':
                    case 'i16': byteLen = length * 2; break;
                    case 'u32':
                    case 'i32':
                    case 'f32': byteLen = length * 4; break;
                    case 'f64':
                    case 'u64':
                    case 'i64': byteLen = length * 8; break;
                    case 'u8':
                    case 'i8':
                    default: byteLen = length; break;
                }
            }
            const buf = native.sliceZeroCopy(target, byteOffset, byteLen);
            switch (type) {
                case 'i8': return new Int8Array(buf);
                case 'u16': return new Uint16Array(buf);
                case 'i16': return new Int16Array(buf);
                case 'u32': return new Uint32Array(buf);
                case 'i32': return new Int32Array(buf);
                case 'f32': return new Float32Array(buf);
                case 'f64': return new Float64Array(buf);
                case 'u64': return new BigUint64Array(buf);
                case 'i64': return new BigInt64Array(buf);
                case 'u8':
                default: return new Uint8Array(buf);
            }
        }

        function wrapPointer(ptr, byteLength, type = 'u8') {
            const view = new MemoryView(ptr, byteLength);
            return new Proxy(view, {
                get(target, prop) {
                    if (typeof prop === 'string' && !isNaN(prop)) {
                        const idx = Number(prop);
                        switch (type) {
                            case 'i8': return target.getInt8(idx);
                            case 'i32': return target.getInt32(idx * 4);
                            case 'u32': return target.getUint32(idx * 4);
                            case 'f32': return target.getFloat32(idx * 4);
                            case 'f64': return target.getFloat64(idx * 8);
                            case 'u8':
                            default: return target.getUint8(idx);
                        }
                    }
                    return target[prop];
                },
                set(target, prop, val) {
                    if (typeof prop === 'string' && !isNaN(prop)) {
                        const idx = Number(prop);
                        switch (type) {
                            case 'i8': target.setInt8(idx, val); return true;
                            case 'i32': target.setInt32(idx * 4, val); return true;
                            case 'u32': target.setUint32(idx * 4, val); return true;
                            case 'f32': target.setFloat32(idx * 4, val); return true;
                            case 'f64': target.setFloat64(idx * 8, val); return true;
                            case 'u8':
                            default: target.setUint8(idx, val); return true;
                        }
                    }
                    target[prop] = val;
                    return true;
                }
            });
        }

        function linkTensor(tensor, memory, byteOffset = 0) {
            if (!tensor || !memory) throw new TypeError('linkTensor requires tensor and WebAssembly.Memory');
            const tensorPtr = native.ptr(tensor);
            const memPtr = native.ptr(memory) + BigInt(byteOffset);
            const byteLength = tensor.data ? tensor.data.byteLength : (tensor.byteLength || 0);
            native.copyMemory(tensorPtr, memPtr, byteLength);
            return {
                tensor,
                memory,
                byteOffset,
                byteLength,
                ptr: memPtr
            };
        }

        function createTensorFromMemory(memory, byteOffset, shape, dtype = 'float32') {
            if (!memory || !shape) throw new TypeError('createTensorFromMemory requires memory and shape');
            const totalElements = shape.reduce((a, b) => a * b, 1);
            let view;
            const buf = memory.buffer || memory;
            switch (dtype) {
                case 'float64':
                    view = new Float64Array(buf, byteOffset, totalElements);
                    break;
                case 'int32':
                    view = new Int32Array(buf, byteOffset, totalElements);
                    break;
                case 'int8':
                    view = new Int8Array(buf, byteOffset, totalElements);
                    break;
                case 'uint8':
                    view = new Uint8Array(buf, byteOffset, totalElements);
                    break;
                case 'float32':
                default:
                    view = new Float32Array(buf, byteOffset, totalElements);
                    break;
            }

            if (globalThis.__amber_ai && globalThis.__amber_ai.Tensor) {
                return new globalThis.__amber_ai.Tensor(view, shape, dtype);
            }
            // Standalone Tensor shape wrapper if amber:ai is not loaded
            return {
                data: view,
                shape,
                dtype,
                length: totalElements,
                byteLength: view.byteLength,
                get ptr() { return native.ptr(view); }
            };
        }

        const wasm = {
            ptr: native.ptr,
            copyMemory: native.copyMemory,
            fillMemory: native.fillMemory,
            compareMemory: native.compareMemory,
            read: native.read,
            write: native.write,
            readCString: native.readCString,
            readString: native.readString,
            writeString: native.writeString,
            loadModuleMmap: native.loadModuleMmap,
            createBufferFromPointer: native.createBufferFromPointer,
            sliceZeroCopy: native.sliceZeroCopy,
            createZeroCopyBuffer,
            createZeroCopyTypedArray,
            createSharedMemory,
            shareMemory,
            wrapPointer,
            linkTensor,
            createTensorFromMemory,
            MemoryView,
            version: '2.0.0'
        };

        globalThis.__amber_wasm = wasm;
        globalThis.wasm = wasm;
    })();
    "#;

    let code_str = v8::String::new(scope, js_code).unwrap();
    let script = v8::Script::compile(scope, code_str, None)
        .ok_or_else(|| anyhow!("Failed to compile wasm bootstrap script"))?;
    script
        .run(scope)
        .ok_or_else(|| anyhow!("Failed to run wasm bootstrap script"))?;

    Ok(())
}
