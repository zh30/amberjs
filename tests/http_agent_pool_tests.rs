// HTTP Agent Connection Pool Tests - v0.3.84
// 测试 HTTP Agent 连接池功能

use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

#[test]
#[serial]
fn test_http_agent_exists() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof http.Agent;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "function", "http.Agent should be a function");
}

#[test]
#[serial]
fn test_http_global_agent_exists() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        typeof http.globalAgent;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "object",
        "http.globalAgent should be an object"
    );
}

#[test]
#[serial]
fn test_http_agent_has_max_free_sockets() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        const agent = new http.Agent();
        agent.maxFreeSockets === 10;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "Agent should have maxFreeSockets = 10"
    );
}

#[test]
#[serial]
fn test_http_agent_has_max_sockets() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        const agent = new http.Agent({ maxSockets: 50 });
        agent.maxSockets === 50;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "Agent should have maxSockets from options"
    );
}

#[test]
#[serial]
fn test_http_agent_has_keep_alive() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        const agent = new http.Agent({ keepAlive: true });
        agent.keepAlive === true;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "Agent should have keepAlive = true from options"
    );
}

#[test]
#[serial]
fn test_http_global_agent_defaults() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        const agent = http.globalAgent;
        agent.maxFreeSockets === 10 && agent.maxSockets === 20 && agent.keepAlive === false;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "globalAgent should have correct defaults"
    );
}

#[test]
#[serial]
fn test_http_agent_get_pool_stats() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        const agent = http.globalAgent;
        typeof agent.getPoolStats === 'function';
        const stats = agent.getPoolStats();
        typeof stats === 'string';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "Agent.getPoolStats should return a string"
    );
}

#[test]
#[serial]
fn test_http_agent_sockets_property() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        const agent = http.globalAgent;
        typeof agent.sockets === 'string';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "Agent.sockets should be a string");
}

#[test]
#[serial]
fn test_http_agent_create_connection() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        const agent = http.globalAgent;
        typeof agent.createConnection === 'function';
        const socket = agent.createConnection();
        typeof socket === 'object' && typeof socket.connect === 'function';
        let threw = false;
        try {
          socket.connect();
        } catch (e) {
          threw = e && String(e.message || e).includes('not implemented');
        }
        threw;
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "Agent.createConnection must fail closed instead of faking a connected socket"
    );
}

#[test]
#[serial]
fn test_http_request_with_agent() {
    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = r#"
        // 创建带有 agent 的请求
        const req = http.request({ hostname: 'jsonplaceholder.typicode.com', agent: undefined }, (res) => {
            // 检查响应对象包含 _poolStats
            typeof res._poolStats === 'string';
        });
        // 验证请求对象被创建
        typeof req === 'object';
    "#;
    let result = runtime.execute_code(code).expect("Execution failed");
    assert_eq!(result.trim(), "true", "Request should work with agent");
}

#[test]
#[serial]
fn test_http_get_with_pool_stats() {
    // G72 `http.get` is sync-buffered: the response callback runs inside get().
    // Preview HTTPS now takes the real TLS path, so this case stays on cleartext
    // `http://` against a local listener (no external network; no Stable claim).
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });
    thread::sleep(Duration::from_millis(30));

    let mut runtime = MinimalRuntime::new().expect("Failed to create runtime");
    let code = format!(
        r#"
        let hasPoolStats = false;
        http.get('http://127.0.0.1:{port}/', (res) => {{
            hasPoolStats = typeof res._poolStats === 'string';
        }});
        hasPoolStats;
        "#,
        port = port
    );
    let result = runtime.execute_code(&code).expect("Execution failed");
    assert_eq!(
        result.trim(),
        "true",
        "http.get response should expose _poolStats string"
    );
}
