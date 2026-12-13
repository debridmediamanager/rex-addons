//! Privileged platform calls never enter the QuickJS sandbox. One request per
//! Unix connection lets long plugin calls run independently of one another.
use serde_json::Value;

type Result = std::result::Result<(u16, Value), (u16, String)>;

#[cfg(not(unix))]
pub fn call(_: &str, _: Value) -> Result {
    Err((501, "the platform worker requires Unix sockets".into()))
}

#[cfg(unix)]
pub fn call(id: &str, request: Value) -> Result {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let socket = std::env::var_os("REX_PLATFORMS_SOCKET")
        .ok_or((503, "set REX_PLATFORMS_SOCKET to enable platform calls".to_string()))?;
    let unavailable = |_| (502, "platform worker unavailable".to_string());
    let mut stream = UnixStream::connect(socket).map_err(unavailable)?;
    stream.set_write_timeout(Some(Duration::from_secs(5))).map_err(unavailable)?;
    stream.set_read_timeout(Some(Duration::from_secs(65))).map_err(unavailable)?;
    let packet = serde_json::json!({"installation": id, "request": request});
    writeln!(stream, "{packet}").map_err(unavailable)?;
    stream.shutdown(std::net::Shutdown::Write).map_err(unavailable)?;
    let mut bytes = vec![];
    stream.take((16 << 20) + 1).read_to_end(&mut bytes).map_err(unavailable)?;
    let invalid = || (502, "invalid platform response".to_string());
    if bytes.len() > 16 << 20 {
        return Err(invalid());
    }
    let mut response: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    match response["status"].as_u64() {
        Some(code @ 200..=599) if response.get("body").is_some() => Ok((code as u16, response["body"].take())),
        _ => Err(invalid()),
    }
}
