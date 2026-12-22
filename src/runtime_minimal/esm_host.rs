//! Host hooks for real ES modules: `import.meta`, builtin module records, and
//! TypeScript dependencies that can only run as ES modules.

use rusty_v8 as v8;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::{MinimalRuntime, ESM_MODULE_LOAD_STATE};
use crate::nodejs_core::commonjs_resolver::{
    builtin_module_url, resolve_esm_module, CommonJsModuleFormat, ResolvedModule,
};

/// Module paths by script id, kept for the lifetime of the context.
///
/// V8 asks for `import.meta` when the expression first runs. That can be in a
/// timer callback, after `ESM_MODULE_LOAD_STATE` has been dropped.
#[derive(Default)]
struct ImportMetaState {
    paths_by_script_id: RefCell<HashMap<i32, PathBuf>>,
    entry_path: RefCell<Option<PathBuf>>,
}

fn import_meta_state(context: &v8::Local<v8::Context>) -> Rc<ImportMetaState> {
    if let Some(state) = context.get_slot::<ImportMetaState>() {
        return state;
    }
    let state = Rc::new(ImportMetaState::default());
    context.set_slot(state.clone());
    state
}

pub(super) fn remember_module_path(scope: &mut v8::PinScope, script_id: i32, path: &Path) {
    let context = scope.get_current_context();
    import_meta_state(&context)
        .paths_by_script_id
        .borrow_mut()
        .insert(script_id, path.to_path_buf());
}

/// Marks the module that `import.meta.main` is `true` for.
pub(super) fn set_entry_module(scope: &mut v8::PinScope, path: &Path) {
    let context = scope.get_current_context();
    *import_meta_state(&context).entry_path.borrow_mut() = Some(path.to_path_buf());
}

fn file_url(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    url::Url::from_file_path(&absolute)
        .map(String::from)
        .unwrap_or_else(|_| format!("file://{}", absolute.display()))
}

pub(super) unsafe extern "C" fn initialize_import_meta_callback(
    context: v8::Local<v8::Context>,
    module: v8::Local<v8::Module>,
    meta: v8::Local<v8::Object>,
) {
    v8::callback_scope!(unsafe let scope, context);
    let state = import_meta_state(&context);
    let path = module
        .script_id()
        .and_then(|script_id| state.paths_by_script_id.borrow().get(&script_id).cloned());
    let Some(path) = path else {
        return;
    };
    let is_main = state.entry_path.borrow().as_deref() == Some(path.as_path());

    let url = v8::String::new(scope, &file_url(&path)).unwrap();
    let filename = v8::String::new(scope, &path.to_string_lossy()).unwrap();
    let dirname = path.parent().unwrap_or(&path).to_string_lossy();
    let dirname = v8::String::new(scope, &dirname).unwrap();
    let main = v8::Boolean::new(scope, is_main);
    let resolve_name = v8::String::new(scope, "resolve").unwrap();
    let Some(resolve) = v8::Function::builder(import_meta_resolve_callback)
        .data(filename.into())
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
    else {
        return;
    };
    resolve.set_name(resolve_name);

    let properties: [(&str, v8::Local<v8::Value>); 5] = [
        ("dirname", dirname.into()),
        ("filename", filename.into()),
        ("main", main.into()),
        ("resolve", resolve.into()),
        ("url", url.into()),
    ];
    for (name, value) in properties {
        let key = v8::String::new(scope, name).unwrap();
        meta.create_data_property(scope, key.into(), value);
    }

    // Share the `process.env` object: it asks the permission broker on every
    // read, so `import.meta.env` cannot expose variables a sandbox denies.
    let process_key = v8::String::new(scope, "process").unwrap();
    let env_key = v8::String::new(scope, "env").unwrap();
    let env = context
        .global(scope)
        .get(scope, process_key.into())
        .and_then(|process| v8::Local::<v8::Object>::try_from(process).ok())
        .and_then(|process| process.get(scope, env_key.into()));
    if let Some(env) = env {
        meta.create_data_property(scope, env_key.into(), env);
    }
}

fn import_meta_resolve_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let referrer = args.data().to_rust_string_lossy(scope);
    let Some(specifier) = args.get(0).to_string(scope) else {
        return;
    };
    let specifier = specifier.to_rust_string_lossy(scope);
    match resolve_to_url(&specifier, Path::new(&referrer)) {
        Ok(url) => {
            let url = v8::String::new(scope, &url).unwrap();
            retval.set(url.into());
        }
        Err(message) => {
            let code = message
                .split(':')
                .next()
                .filter(|prefix| prefix.starts_with("ERR_"))
                .unwrap_or("ERR_MODULE_NOT_FOUND")
                .to_string();
            let message = v8::String::new(scope, &message).unwrap();
            let error = v8::Exception::error(scope, message);
            if let Ok(error) = v8::Local::<v8::Object>::try_from(error) {
                let key = v8::String::new(scope, "code").unwrap();
                let code = v8::String::new(scope, &code).unwrap();
                error.set(scope, key.into(), code.into());
            }
            scope.throw_exception(error);
        }
    }
}

fn is_path_specifier(specifier: &str) -> bool {
    specifier.starts_with("./")
        || specifier.starts_with("../")
        || specifier == "."
        || specifier == ".."
        || Path::new(specifier).is_absolute()
}

/// The URL `import(specifier)` would load. As in Node, a path or URL specifier
/// does not have to exist; an unresolvable package throws.
fn resolve_to_url(specifier: &str, referrer: &Path) -> Result<String, String> {
    if let Some(builtin_url) = resolve_builtin_url(specifier, referrer) {
        return Ok(builtin_url);
    }
    let error = match MinimalRuntime::resolve_esm_candidate_path(specifier, referrer) {
        Ok(path) => return Ok(file_url(&path)),
        Err(error) => error,
    };
    if is_path_specifier(specifier) {
        return url::Url::parse(&file_url(referrer))
            .and_then(|base| base.join(specifier))
            .map(String::from)
            .map_err(|error| format!("Invalid module specifier '{specifier}': {error}"));
    }
    match url::Url::parse(specifier) {
        Ok(url) if url.scheme() != "node" => Ok(url.into()),
        _ => Err(error),
    }
}

/// `node:…` / `amber:…` URL when `specifier` resolves to a builtin module.
fn resolve_builtin_url(specifier: &str, referrer: &Path) -> Option<String> {
    if is_path_specifier(specifier) || specifier.starts_with("file:") {
        return None;
    }
    let parent_dir = referrer.parent().unwrap_or_else(|| Path::new("."));
    match resolve_esm_module(specifier, parent_dir) {
        Ok(ResolvedModule::Builtin(name)) => Some(builtin_module_url(&name)),
        _ => None,
    }
}

impl MinimalRuntime {
    /// Module record for a builtin specifier, or `None` when `specifier` does
    /// not name a builtin.
    ///
    /// The exports come from the global `require`, so everything `require` can
    /// load is importable and both sides share one exports object.
    pub(super) fn load_esm_builtin_module<'scope>(
        scope: &mut v8::PinScope<'scope, '_>,
        specifier: &str,
        referrer_path: &Path,
    ) -> Option<Result<(v8::Local<'scope, v8::Module>, PathBuf), String>> {
        let builtin_url = resolve_builtin_url(specifier, referrer_path)?;
        let module_path = PathBuf::from(format!("amberjs:builtin:{builtin_url}"));
        let cached_module = ESM_MODULE_LOAD_STATE.with(|state| {
            state
                .borrow()
                .as_ref()
                .and_then(|state| state.modules_by_path.get(&module_path).cloned())
        });
        if let Some(cached_module) = cached_module {
            return Some(Ok((v8::Local::new(scope, cached_module), module_path)));
        }

        let exports = match Self::require_builtin_for_esm(scope, &builtin_url) {
            Ok(exports) => exports,
            Err(error) => return Some(Err(error)),
        };
        // `amber:*` modules define `default` for ES importers. Node modules
        // that carry one keep Node's rule: `default` is `module.exports`.
        let default_export = if builtin_url.starts_with("node:") {
            None
        } else {
            let default_key = v8::String::new(scope, "default").unwrap();
            v8::Local::<v8::Object>::try_from(exports)
                .ok()
                .and_then(|exports| exports.get(scope, default_key.into()))
                .filter(|value| !value.is_undefined())
        };
        let module = match Self::create_exports_synthetic_module(
            scope,
            &builtin_url,
            exports,
            default_export.unwrap_or(exports),
        ) {
            Ok(module) => module,
            Err(error) => return Some(Err(error)),
        };
        let module_global = v8::Global::new(scope, module);
        ESM_MODULE_LOAD_STATE.with(|state| {
            if let Some(state) = state.borrow_mut().as_mut() {
                state
                    .modules_by_path
                    .insert(module_path.clone(), module_global);
            }
        });
        Some(Ok((module, module_path)))
    }

    fn require_builtin_for_esm<'scope>(
        scope: &mut v8::PinScope<'scope, '_>,
        builtin_url: &str,
    ) -> Result<v8::Local<'scope, v8::Value>, String> {
        let global = scope.get_current_context().global(scope);
        let require_key = v8::String::new(scope, "require").unwrap();
        let require_fn = global
            .get(scope, require_key.into())
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
            .ok_or_else(|| "global require is not callable".to_string())?;
        let specifier = v8::String::new(scope, builtin_url).unwrap();
        let undefined = v8::undefined(scope);

        let exports = {
            v8::tc_scope!(let tc, scope);
            match require_fn.call(tc, undefined.into(), &[specifier.into()]) {
                Some(exports) => Ok(v8::Global::new(tc, exports)),
                None => Err(tc
                    .exception()
                    .map(|error| error.to_rust_string_lossy(tc))
                    .unwrap_or_else(|| "unknown error".to_string())),
            }
        };
        match exports {
            Ok(exports) => Ok(v8::Local::new(scope, exports)),
            Err(error) => Err(format!(
                "Cannot load builtin module '{builtin_url}': {error}"
            )),
        }
    }

    /// What `require()` of an ES module returns: the namespace, unless the
    /// module picks another value with Node's `export { x as "module.exports" }`.
    pub(super) fn require_esm_exports<'scope>(
        scope: &mut v8::PinScope<'scope, '_>,
        namespace: v8::Local<'scope, v8::Value>,
    ) -> v8::Local<'scope, v8::Value> {
        let key = v8::String::new(scope, "module.exports").unwrap();
        v8::Local::<v8::Object>::try_from(namespace)
            .ok()
            .filter(|namespace| namespace.has(scope, key.into()) == Some(true))
            .and_then(|namespace| namespace.get(scope, key.into()))
            .unwrap_or(namespace)
    }

    /// Source text and file fingerprint for a dependency that must be compiled
    /// as an ES module, or `None` when it loads through `require`.
    ///
    /// TypeScript with module syntax (`import` / `export` / `import.meta`) is
    /// only valid as a module; the CommonJS wrapper rejects it.
    pub(super) fn read_esm_dependency_source(
        module_path: &Path,
        module_format: CommonJsModuleFormat,
    ) -> Result<Option<(String, [u8; 32])>, String> {
        let is_typescript = matches!(
            module_format,
            CommonJsModuleFormat::TypeScript | CommonJsModuleFormat::TypeScriptJsx
        );
        if module_format != CommonJsModuleFormat::EsModule && !is_typescript {
            return Ok(None);
        }

        crate::permissions::check_global_permission(
            crate::permissions::PermissionKind::FileSystem,
            crate::permissions::PermissionAction::Read,
            crate::permissions::ResourceId::Path(module_path.to_path_buf()),
        )
        .map_err(|error| error.to_string())?;
        let source = std::fs::read_to_string(module_path).map_err(|error| {
            format!(
                "Cannot read ES module '{}': {}",
                module_path.display(),
                error
            )
        })?;
        let fingerprint = Self::esm_source_fingerprint(source.as_bytes());
        if !is_typescript {
            return Ok(Some((source, fingerprint)));
        }

        let filename = module_path.to_string_lossy();
        if !crate::typescript::has_module_syntax(&source, &filename) {
            return Ok(None);
        }
        let js_code = crate::typescript::compile_typescript(&source, &filename)?.js_code;
        Ok(Some((js_code, fingerprint)))
    }
}
