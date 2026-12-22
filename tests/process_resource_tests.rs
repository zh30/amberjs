// v0.3.241: process.memory() 和 process.cpuUsage() 真实数据测试
// 测试改进后的内存和 CPU 使用统计功能

use serial_test::serial;

/// Test process.memory() exists
#[test]
#[serial]
fn test_memory_exists() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof process.memory;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "function",
        "process.memory should be a function"
    );
}

/// Test process.memory() returns object with heapUsed
#[test]
#[serial]
fn test_memory_returns_object_with_heap_used() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let mem = process.memory();
        typeof mem.heapUsed === 'number';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.memory() should return object with heapUsed"
    );
}

/// Test process.memory() returns object with heapTotal
#[test]
#[serial]
fn test_memory_returns_object_with_heap_total() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let mem = process.memory();
        typeof mem.heapTotal === 'number';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.memory() should return object with heapTotal"
    );
}

/// Test process.memory() returns object with external
#[test]
#[serial]
fn test_memory_returns_object_with_external() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let mem = process.memory();
        typeof mem.external === 'number';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.memory() should return object with external"
    );
}

/// Test process.memory() keeps the memoryUsage-compatible shape
#[test]
#[serial]
fn test_memory_returns_memory_usage_shape() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let mem = process.memory();
        typeof mem.heapTotal === 'number' &&
        typeof mem.heapUsed === 'number' &&
        typeof mem.rss === 'number' &&
        typeof mem.external === 'number' &&
        typeof mem.arrayBuffers === 'object';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.memory() should match process.memoryUsage() object shape"
    );
}

/// Test process.memory() heapUsed is positive (real data, not estimate)
#[test]
#[serial]
fn test_memory_heap_used_is_positive() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let mem = process.memory();
        mem.heapUsed > 0;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.memory().heapUsed should be > 0"
    );
}

/// Test process.memory() heapTotal is positive
#[test]
#[serial]
fn test_memory_heap_total_is_positive() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let mem = process.memory();
        mem.heapTotal > 0;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.memory().heapTotal should be > 0"
    );
}

/// Test process.memory() heapUsed <= heapTotal
#[test]
#[serial]
fn test_memory_heap_used_le_heap_total() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let mem = process.memory();
        mem.heapUsed <= mem.heapTotal;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "heapUsed should be <= heapTotal");
}

/// Test process.cpuUsage() exists
#[test]
#[serial]
fn test_cpu_usage_exists() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof process.cpuUsage;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "function",
        "process.cpuUsage should be a function"
    );
}

/// Test process.cpuUsage() returns object
#[test]
#[serial]
fn test_cpu_usage_returns_object() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof process.cpuUsage();
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "object",
        "process.cpuUsage() should return object"
    );
}

/// Test process.cpuUsage() returns object with user property
#[test]
#[serial]
fn test_cpu_usage_returns_object_with_user() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let cpu = process.cpuUsage();
        typeof cpu.user === 'number';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.cpuUsage() should return object with user"
    );
}

/// Test process.cpuUsage() returns object with system property
#[test]
#[serial]
fn test_cpu_usage_returns_object_with_system() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let cpu = process.cpuUsage();
        typeof cpu.system === 'number';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.cpuUsage() should return object with system"
    );
}

/// Test process.cpuUsage() user is non-negative
#[test]
#[serial]
fn test_cpu_usage_user_non_negative() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let cpu = process.cpuUsage();
        cpu.user >= 0;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "cpuUsage().user should be >= 0");
}

/// Test process.cpuUsage() system is non-negative
#[test]
#[serial]
fn test_cpu_usage_system_non_negative() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let cpu = process.cpuUsage();
        cpu.system >= 0;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "cpuUsage().system should be >= 0");
}

/// Test process.cpuUsage() with previous value returns delta
#[test]
#[serial]
fn test_cpu_usage_with_previous() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let prev = process.cpuUsage();
        // Do some work
        let sum = 0;
        for (let i = 0; i < 1000; i++) { sum += i; }
        let curr = process.cpuUsage(prev);
        typeof curr.user === 'number' && typeof curr.system === 'number';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "process.cpuUsage(prev) should return delta"
    );
}

/// Test process.uptime() exists and returns number
#[test]
#[serial]
fn test_uptime_exists() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof process.uptime;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "function",
        "process.uptime should be a function"
    );
}

/// Test process.uptime() returns positive number
#[test]
#[serial]
fn test_uptime_returns_positive() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let up = process.uptime();
        typeof up === 'number' && up >= 0;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "process.uptime() should return >= 0");
}

// v0.3.242: process.setMaxListeners() and getMaxListeners() tests

/// Test process.setMaxListeners() exists
#[test]
#[serial]
fn test_set_max_listeners_exists() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof process.setMaxListeners;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "function",
        "process.setMaxListeners should be a function"
    );
}

/// Test process.getMaxListeners() exists
#[test]
#[serial]
fn test_get_max_listeners_exists() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof process.getMaxListeners;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "function",
        "process.getMaxListeners should be a function"
    );
}

/// Test process.getMaxListeners() returns default value (10)
#[test]
#[serial]
fn test_get_max_listeners_default() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        process.getMaxListeners();
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "10", "Default max listeners should be 10");
}

/// Test process.setMaxListeners() returns process object (chainable)
#[test]
#[serial]
fn test_set_max_listeners_returns_process() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        let result = process.setMaxListeners(20);
        result === process;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "setMaxListeners should return process for chaining"
    );
}

/// Test process.setMaxListeners() sets the default max listeners value
#[test]
#[serial]
fn test_set_max_listeners_sets_value() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        process.setMaxListeners(25);
        process.getMaxListeners() === 25;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "setMaxListeners should set the default max listeners value"
    );
}

/// Test process.setMaxListeners() with 0 means unlimited
#[test]
#[serial]
fn test_set_max_listeners_unlimited() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        process.setMaxListeners(0);
        process.getMaxListeners() === 0;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "0 should mean unlimited");
}

/// Node 22: a negative max listeners value throws ERR_OUT_OF_RANGE
#[test]
#[serial]
fn test_set_max_listeners_negative_throws_range_error() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        (() => {
            try { process.setMaxListeners(-5); return false; } catch (e) {
                return e.name === 'RangeError' && e.code === 'ERR_OUT_OF_RANGE'
                    && e instanceof RangeError;
            }
        })()
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "Node 22 throws RangeError for -5");
}

/// Node 22: setMaxListeners() with no argument throws ERR_INVALID_ARG_TYPE
#[test]
#[serial]
fn test_set_max_listeners_no_args() {
    let mut runtime = amberjs::runtime_minimal::MinimalRuntime::new().expect("Execution failed");
    let code = r#"
        (() => {
            try { process.setMaxListeners(); return false; } catch (e) {
                return e.name === 'TypeError' && e.code === 'ERR_INVALID_ARG_TYPE'
                    && e.message.includes('Received undefined');
            }
        })()
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "Node 22 throws TypeError for undefined"
    );
}

/// Test process.setMaxListeners() supports chaining
#[test]
#[serial]
fn test_set_max_listeners_chainable() {
    let mut runtime =
        amberjs::runtime_minimal::MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        process.setMaxListeners(15)
              .setMaxListeners(20)
              .setMaxListeners(0);
        process.getMaxListeners() === 0;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "setMaxListeners should be chainable");
}
