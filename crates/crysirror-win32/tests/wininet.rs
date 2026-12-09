// SPDX-License-Identifier: MPL-2.0
use crysirror_core::service::HttpResponse;
use crysirror_win32::{dll::resolve, wininet::*};

#[test]
fn lookup_checks_module_name_export_case_and_abi() {
    assert_eq!(
        resolve("WinINet.DLL", "InternetOpenUrl", "LPPLLP", "L")
            .unwrap()
            .name,
        "InternetOpenUrlA"
    );
    assert!(resolve("kernel32", "InternetOpenUrl", "lppllp", "l").is_none());
    assert!(resolve("wininet", "internetopenurl", "lppllp", "l").is_none());
    assert!(resolve("wininet", "InternetOpenUrlW", "lppllp", "l").is_none());
    assert!(resolve("wininet", "InternetOpenUrlA", "lp", "l").is_none());
    assert!(resolve("user32", "keybd_event", "llll", "").is_some());
}

fn response() -> HttpResponse {
    HttpResponse {
        status: 404,
        headers: vec![
            ("content-length".into(), "3".into()),
            ("content-type".into(), "text/plain".into()),
            ("content-type".into(), "x/test".into()),
        ],
        body: vec![0, 255, 42],
    }
}

#[test]
fn handles_own_responses_last_error_and_independent_cursors() {
    let mut api = Internet::default();
    let s = api.open("rgss", 1, "", "", 0).unwrap();
    let c = api.connect(s, "example.test", 8080, 3, 1, 42).unwrap();
    assert!(matches!(
        api.prepare_url(c, "http://example.test/".into(), "", 0),
        Err(WRONG_HANDLE_TYPE)
    ));
    let target = api.connection(c).unwrap();
    assert_eq!(
        (
            target.server.as_str(),
            target.port,
            target.flags,
            target.context
        ),
        ("example.test", 8080, 1, 42)
    );
    let req = api
        .prepare_url(
            s,
            "http://example.test/".into(),
            "X-Test: 1\r\n",
            0x2000_0000,
        )
        .unwrap();
    assert_eq!(
        req.headers,
        [
            ("X-Test".into(), "1".into()),
            ("User-Agent".into(), "rgss".into())
        ]
    );
    assert!(matches!(
        api.prepare_url(s, "x".into(), "", 1),
        Err(NOT_SUPPORTED)
    ));
    let a = api.attach(s, response()).unwrap();
    let b = api.attach(s, response()).unwrap();
    assert_eq!(
        api.read_checked(a, 2, |bytes| {
            assert_eq!(bytes, &[0, 255]);
            Err(87)
        }),
        Err(87)
    );
    assert_eq!(api.read(a, 1).unwrap(), &[0]);
    assert_eq!(api.read(a, 99).unwrap(), &[255, 42]);
    assert!(api.read(a, 1).unwrap().is_empty());
    assert_eq!(api.read(b, 2).unwrap(), &[0, 255]);
    assert_eq!(api.close(c), Ok(1));
    assert_eq!(api.result(Err(INVALID_HANDLE)), 0);
    assert_eq!(api.result(Ok(1)), 1);
    assert_eq!(api.last_error(), INVALID_HANDLE);
    assert_eq!(Internet::default().last_error(), 0);
    api.close(s).unwrap();
    assert_eq!(api.read(b, 1), Err(INVALID_HANDLE));
    assert_eq!(api.close(a), Err(INVALID_HANDLE));
}

#[test]
fn header_query_insufficient_size_numeric_and_enumeration() {
    let mut api = Internet::default();
    let s = api.open("", 0, "", "", 0).unwrap();
    let r = api.attach(s, response()).unwrap();
    let (mut len, mut ix) = (0, 0);
    assert_eq!(api.query(r, 5, &mut len, &mut ix), Err(INSUFFICIENT_BUFFER));
    assert_eq!((len, ix), (2, 0));
    assert_eq!(api.query(r, 5, &mut len, &mut ix).unwrap(), b"3\0");
    assert_eq!((len, ix), (1, 1));
    assert_eq!(api.query(r, 5, &mut len, &mut ix), Err(HEADER_NOT_FOUND));
    len = 128;
    assert_eq!(api.query(r, 1, &mut len, &mut ix).unwrap(), b"x/test\0");
    ix = 0;
    assert_eq!(
        api.query(r, 0x2000_0013, &mut len, &mut ix).unwrap(),
        404u32.to_le_bytes()
    );
    assert_eq!(len, 4);
}
