use super::*;
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};

#[test]
fn proxy_only_accepts_local_http_ports() {
    for addr in ["7897", "127.0.0.1:7897", "http://localhost:7897/"] {
        assert_eq!(proxy::port(addr).unwrap().get(), 7897);
    }
    for addr in [
        "0",
        "65536",
        "http://user@localhost:80",
        "host:80",
        "socks5://127.0.0.1:1080",
    ] {
        assert_eq!(proxy::port(addr), None);
    }
}

#[test]
fn resume_through_local_proxy_after_restart_and_interruption() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().try_into().unwrap();
    let home = root()
        .unwrap()
        .join(format!("resume-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let release = Release {
        version: "99.0.0".into(),
        notes: String::new(),
        package: Package {
            file: "test.zip".into(),
            size: 6,
            sha256: sha256(b"abcdef"),
        },
    };
    let cache = download::partial(&home, &release);
    let waits = RefCell::new(Vec::new());
    let get = || {
        download::package(
            &home,
            &release,
            "http://updates.invalid/file",
            Some(port),
            |_| {},
            |s| waits.borrow_mut().push(s),
        )
    };
    let proxy = std::thread::spawn(move || {
        for (offset, response) in [
            (
                2,
                "206 Partial Content\r\nContent-Range: bytes 2-5/6\r\n\r\ncd",
            ),
            (
                4,
                "206 Partial Content\r\nContent-Range: bytes 4-5/6\r\n\r\nef",
            ),
            (3, "200 OK\r\n\r\nabcdef"),
            (
                2,
                "206 Partial Content\r\nContent-Range: bytes 1-5/6\r\n\r\nbcdef",
            ),
            (0, "200 OK\r\n\r\nbroken"),
            (0, "503 Service Unavailable\r\n\r\n"),
            (0, "404 Not Found\r\n\r\n"),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let headers: Vec<_> = BufReader::new(&stream)
                .lines()
                .map(|line| line.unwrap())
                .take_while(|line| !line.is_empty())
                .map(|line| line.to_ascii_lowercase())
                .collect();
            assert!(headers[0].contains("http://updates.invalid/file"));
            let range = headers.iter().find(|h| h.starts_with("range:"));
            assert_eq!(
                range.cloned(),
                (offset > 0).then(|| format!("range: bytes={offset}-"))
            );
            let (status, body) = response.split_once("\r\n").unwrap();
            write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n{body}").unwrap();
        }
    });
    fs::write(&cache, b"ab").unwrap();
    assert_eq!(get().unwrap(), b"abcdef");
    assert_eq!(get().unwrap(), b"abcdef");
    fs::write(&cache, b"bad").unwrap();
    assert_eq!(get().unwrap(), b"abcdef");
    fs::write(&cache, b"ab").unwrap();
    assert_eq!(get().unwrap_err().code, "update");
    assert_eq!(fs::metadata(&cache).unwrap().len(), 0);
    assert!(get().unwrap_err().detail.contains("404"));
    assert_eq!(waits.into_inner(), [2, 2, 2]);
    proxy.join().unwrap();
    fs::remove_file(cache).unwrap();
    fs::remove_dir(home).unwrap();
}
