use std::{ffi::c_void, io, mem, ptr};
use windows_sys::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);
impl Handle {
    fn new(pointer: *mut c_void) -> io::Result<Self> {
        if pointer.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(pointer))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
fn ok(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
/// A connection to one host. Requests on it reuse the same socket.
struct Connection {
    // Fields drop in order: the connection has to close before its session.
    handle: Handle,
    _session: Handle,
}
impl Connection {
    fn open(host: &str) -> io::Result<Self> {
        let host = wide(host);
        let agent = wide("Fenn-Quran/2.0");
        // All handles are confined to one blocking worker call.
        unsafe {
            let session = Handle::new(WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            ))?;
            ok(WinHttpSetTimeouts(session.0, 8000, 12000, 15000, 15000))?;
            Ok(Self {
                handle: Handle::new(WinHttpConnect(session.0, host.as_ptr(), 443, 0))?,
                _session: session,
            })
        }
    }
    /// Sends a request without a body and returns it with the response's status.
    fn send(&self, verb: &str, path: &str) -> io::Result<(Handle, u32)> {
        let verb = wide(verb);
        let path = wide(path);
        // WinHTTP validates TLS.
        unsafe {
            let request = Handle::new(WinHttpOpenRequest(
                self.handle.0,
                verb.as_ptr(),
                path.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            ok(WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&raw const policy).cast(),
                mem::size_of::<u32>() as u32,
            ))?;
            ok(WinHttpSendRequest(
                request.0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                0,
                0,
            ))?;
            ok(WinHttpReceiveResponse(request.0, ptr::null_mut()))?;
            let status = number(&request, WINHTTP_QUERY_STATUS_CODE)?;
            Ok((request, status))
        }
    }
}
fn number(request: &Handle, header: u32) -> io::Result<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    ok(unsafe {
        WinHttpQueryHeaders(
            request.0,
            header | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&raw mut value).cast(),
            &mut size,
            ptr::null_mut(),
        )
    })?;
    Ok(value)
}
pub fn get(host: &str, path: &str) -> Result<(u32, Vec<u8>), String> {
    if !matches!(
        host,
        "api.alquran.cloud" | "api.quran.com" | "quranenc.com" | "everyayah.com"
    ) {
        return Err("Unknown Quran provider.".into());
    }
    let connection = Connection::open(host).map_err(|e| e.to_string())?;
    let (request, status) = connection.send("GET", path).map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    if status == 200 {
        let mut chunk = [0u8; 8192];
        loop {
            let mut read = 0;
            ok(unsafe {
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut read,
                )
            })
            .map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            if body.len() + read as usize > 8 * 1024 * 1024 {
                return Err("Quran provider response is too large.".into());
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
    }
    Ok((status, body))
}
/// The sizes in bytes of files on one of the recitation hosts, without
/// downloading them. A file the host does not have counts as 0.
pub fn sizes(urls: &[Option<String>]) -> Result<Vec<u64>, String> {
    let mut open: Option<(&str, Connection)> = None;
    let mut sizes = Vec::with_capacity(urls.len());
    for url in urls {
        let Some((host, path)) = url
            .as_deref()
            .and_then(|u| u.strip_prefix("https://")?.split_once('/'))
        else {
            sizes.push(0);
            continue;
        };
        let connection = match open.take().filter(|(old, _)| *old == host) {
            Some((_, connection)) => connection,
            None => Connection::open(host).map_err(|e| e.to_string())?,
        };
        let (request, status) = connection
            .send("HEAD", &format!("/{path}"))
            .map_err(|e| e.to_string())?;
        sizes.push(match status {
            200 => number(&request, WINHTTP_QUERY_CONTENT_LENGTH)
                .map_err(|e| e.to_string())?
                .into(),
            404 => 0,
            _ => return Err(format!("The provider returned HTTP {status}.")),
        });
        open = Some((host, connection));
    }
    Ok(sizes)
}
