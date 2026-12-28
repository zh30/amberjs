// Preview web-01 globals: URL object URLs, MessageEvent, Performance/CryptoKey
// constructors, and fetch of data:/blob: URLs. These stay outside the Stable
// G9/G10/G12/G13/G14 contracts.

use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;

fn run_js(code: &str) -> String {
    MinimalRuntime::new()
        .expect("runtime")
        .execute_code(code)
        .unwrap_or_else(|error| panic!("execution failed: {error}"))
        .trim()
        .to_string()
}

#[test]
#[serial]
fn preview_constructors_exist_and_instanceof_matches() {
    let output = run_js(
        r#"
        let perfThrow = false;
        let keyThrow = false;
        let entryThrow = false;
        let subtleThrow = false;
        try { new Performance(); } catch (e) { perfThrow = e instanceof TypeError; }
        try { new CryptoKey(); } catch (e) { keyThrow = e instanceof TypeError; }
        try { new PerformanceEntry(); } catch (e) { entryThrow = e instanceof TypeError; }
        try { new SubtleCrypto(); } catch (e) { subtleThrow = e instanceof TypeError; }
        [
            typeof URL.createObjectURL,
            typeof URL.revokeObjectURL,
            typeof MessageEvent,
            typeof Performance,
            typeof PerformanceEntry,
            typeof CryptoKey,
            typeof SubtleCrypto,
            performance instanceof Performance,
            crypto.subtle instanceof SubtleCrypto,
            perfThrow, keyThrow, entryThrow, subtleThrow
        ].join('|');
        "#,
    );
    assert_eq!(
        output,
        "function|function|function|function|function|function|function|true|true|true|true|true|true"
    );
}

#[test]
#[serial]
fn message_event_constructor_and_channel_dispatch() {
    let output = run_js(
        r#"
        const event = new MessageEvent('message', {
            data: { n: 7 },
            origin: 'https://example.test',
            lastEventId: 'abc',
            ports: []
        });
        let missing = false;
        try { new MessageEvent(); } catch (e) { missing = e instanceof TypeError; }
        const channel = new MessageChannel();
        let seen = '';
        channel.port2.onmessage = (ev) => {
            seen = [ev.type, ev.data, ev.origin, ev.lastEventId, Array.isArray(ev.ports)].join(',');
        };
        channel.port2.start();
        channel.port1.postMessage('hello');
        [
            event instanceof MessageEvent,
            event instanceof Event,
            event.data.n,
            event.origin,
            event.lastEventId,
            event.source === null,
            missing,
            seen
        ].join('|');
        "#,
    );
    assert_eq!(
        output,
        "true|true|7|https://example.test|abc|true|true|message,hello,,,true"
    );
}

#[test]
#[serial]
fn object_url_round_trip_and_revoke() {
    let output = run_js(
        r#"
        const blob = new Blob(['amber-bytes'], { type: 'text/plain' });
        const url = URL.createObjectURL(blob);
        let bad = false;
        try { URL.createObjectURL({}); } catch (e) { bad = e instanceof TypeError; }
        URL.revokeObjectURL(url);
        [
            url.startsWith('blob:'),
            URL.createObjectURL(blob).startsWith('blob:'),
            bad
        ].join('|');
        "#,
    );
    assert_eq!(output, "true|true|true");
}

#[test]
#[serial]
fn fetch_data_and_blob_urls() {
    let output = run_js(
        r#"
        (async () => {
            const blob = new Blob(['blob-body'], { type: 'text/plain' });
            const blobUrl = URL.createObjectURL(blob);
            const plain = await fetch('data:text/plain,hello%20amber');
            const encoded = await fetch('data:text/plain;base64,YW1iZXI=');
            const fromBlob = await fetch(blobUrl);
            URL.revokeObjectURL(blobUrl);
            const revoked = await fetch(blobUrl);
            return [
                plain.status,
                await plain.text(),
                plain.headers.get('content-type'),
                encoded.status,
                await encoded.text(),
                fromBlob.status,
                await fromBlob.text(),
                fromBlob.headers.get('content-type'),
                revoked.status
            ].join('|');
        })();
        "#,
    );
    assert_eq!(
        output,
        "200|hello amber|text/plain|200|amber|200|blob-body|text/plain|404"
    );
}

#[test]
#[serial]
fn performance_entries_and_generated_keys_are_branded() {
    let output = run_js(
        r#"
        (async () => {
            performance.mark('web-01-mark');
            const entry = performance.getEntriesByName('web-01-mark')[0];
            const key = await crypto.subtle.generateKey(
                { name: 'AES-GCM', length: 256 },
                true,
                ['encrypt', 'decrypt']
            );
            return [
                entry instanceof PerformanceEntry,
                entry.entryType,
                key instanceof CryptoKey,
                key.type,
                key.algorithm.name
            ].join('|');
        })();
        "#,
    );
    assert_eq!(output, "true|mark|true|secret|AES-GCM");
}
