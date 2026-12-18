//! Web requests through WinHTTP, the HTTP client that comes with Windows. It checks certificates against
//! Windows' own store and follows the PC's proxy settings, and it keeps a TLS library out of the app.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows_sys::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
    WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};

use crate::system::{USER_AGENT, last_error, wide};

pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The handle came from WinHTTP and belongs to this value alone, so it is closed once, here.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// What went wrong, in words: WinHTTP's errors aren't in Windows' general list of messages.
fn describe(code: u32) -> String {
    let text = match code {
        12002 => "the server didn't answer in time",
        12005 | 12006 => "the address isn't valid",
        12007 => "the server's name couldn't be found; is the PC online?",
        12029 => "couldn't connect to the server; is the PC online?",
        12030 => "the connection was closed before the answer arrived",
        12152 => "the server's answer couldn't be read",
        12175 | 12038 | 12037 | 12045 | 12169 => "the server's certificate couldn't be trusted",
        _ => return format!("network error {code}"),
    };
    format!("{text} (network error {code})")
}

fn check(ok: i32) -> Result<(), String> {
    if ok != 0 { Ok(()) } else { Err(describe(last_error())) }
}

/// Fetch `url` with GET, giving up after `timeout` for any one step of the exchange, once the answer has taken
/// longer than `total` to arrive, and on answers larger than `limit` bytes. Redirects are followed; any HTTP
/// status comes back as a response.
pub fn get(
    url: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
    total: Duration,
    limit: usize,
) -> Result<Response, String> {
    let started = Instant::now();
    let url_text = wide(url);
    // SAFETY: The struct holds only numbers and pointers, for which all zeros are valid.
    let mut parts: URL_COMPONENTS = unsafe { std::mem::zeroed() };
    parts.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
    // Lengths without buffers: WinHTTP points into the address instead of copying.
    parts.dwHostNameLength = u32::MAX;
    parts.dwUrlPathLength = u32::MAX;
    parts.dwExtraInfoLength = u32::MAX;
    // SAFETY: The address ends with a zero, a length of 0 says so, and the struct's size is set. The pointers it
    // returns aren't read through: `slice` works out from them where the parts lie in `url_text`.
    check(unsafe { WinHttpCrackUrl(url_text.as_ptr(), 0, 0, &mut parts) })?;
    // A part of the address, by where it starts and how many UTF-16 units it has. One that isn't there, or that
    // doesn't lie inside `url_text`, is empty.
    let slice = |start: *const u16, length: u32| -> String {
        let Some(offset) = start.addr().checked_sub(url_text.as_ptr().addr()) else { return String::new() };
        let offset = offset / size_of::<u16>();
        offset
            .checked_add(length as usize)
            .and_then(|end| url_text.get(offset..end))
            .map(String::from_utf16_lossy)
            .unwrap_or_default()
    };
    let host = slice(parts.lpszHostName, parts.dwHostNameLength);
    let mut path = slice(parts.lpszUrlPath, parts.dwUrlPathLength);
    path.push_str(&slice(parts.lpszExtraInfo, parts.dwExtraInfoLength));
    if path.is_empty() {
        path.push('/');
    }
    // INTERNET_SCHEME_HTTPS.
    let secure = parts.nScheme == 2;

    let agent = wide(USER_AGENT);
    // SAFETY: The agent's name ends with a zero and outlives the call; null proxy names are what this access type
    // wants.
    let mut session = Handle(unsafe {
        WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0)
    });
    if session.0.is_null() {
        // SAFETY: As for the first try; the failed one left a null handle, which is not closed.
        session = Handle(unsafe {
            WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, std::ptr::null(), std::ptr::null(), 0)
        });
    }
    if session.0.is_null() {
        return Err(describe(last_error()));
    }
    let milliseconds = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: `session` is an open session handle, and the rest are plain numbers.
    check(unsafe { WinHttpSetTimeouts(session.0, milliseconds, milliseconds, milliseconds, milliseconds) })?;

    let host = wide(&host);
    // SAFETY: The host name ends with a zero and lives as long as the connection, and `session` is open.
    let connection = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), parts.nPort, 0) });
    if connection.0.is_null() {
        return Err(describe(last_error()));
    }
    let (verb, path) = (wide("GET"), wide(&path));
    // SAFETY: Verb and path end with a zero and live as long as the request; the null pointers are WinHTTP's values
    // for the default version, no referrer and the default types.
    let request = Handle(unsafe {
        WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 },
        )
    });
    if request.0.is_null() {
        return Err(describe(last_error()));
    }
    if !headers.is_empty() {
        let text: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: The length passed is that of `text` in UTF-16 units, which is what WinHTTP counts in.
        check(unsafe {
            WinHttpAddRequestHeaders(
                request.0,
                text.as_ptr(),
                text.len() as u32,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        })?;
    }
    // SAFETY: The request handle is open, and null with a length of 0 means no extra headers and no body.
    check(unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) })?;
    // SAFETY: The request handle is open, and the reserved pointer is null as it must be.
    check(unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) })?;

    let mut status = 0u32;
    let mut size = 4u32;
    // SAFETY: A numeric query writes one u32: the buffer is `status`, and `size` says 4 bytes.
    check(unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&mut status as *mut u32).cast(),
            &mut size,
            std::ptr::null_mut(),
        )
    })?;

    let mut body = Vec::new();
    loop {
        let mut available = 0u32;
        // SAFETY: The request handle is open, and `available` is a local u32 for the answer.
        check(unsafe { WinHttpQueryDataAvailable(request.0, &mut available) })?;
        if available == 0 {
            break;
        }
        if body.len() + available as usize > limit {
            return Err(format!("the answer is larger than the {} MB expected", limit.div_ceil(1024 * 1024)));
        }
        // A server that sends a little now and then would never run into `timeout`.
        if started.elapsed() > total {
            return Err(format!("the answer took longer than {} seconds to arrive", total.as_secs()));
        }
        let start = body.len();
        body.resize(start + available as usize, 0);
        let mut read = 0u32;
        // SAFETY: `body[start..]` was just resized to exactly `available` bytes, the most WinHTTP is told to write.
        check(unsafe { WinHttpReadData(request.0, body[start..].as_mut_ptr().cast(), available, &mut read) })?;
        body.truncate(start + read as usize);
        if read == 0 {
            break;
        }
    }
    Ok(Response { status, body })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// The address of a server on this PC that answers one request with `body`: all at once, or one byte every
    /// `pause`.
    pub fn serve(body: Vec<u8>, pause: Duration) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            if pause.is_zero() {
                let _ = stream.write_all(&body);
                return;
            }
            for byte in body {
                std::thread::sleep(pause);
                if stream.write_all(&[byte]).is_err() {
                    break;
                }
            }
        });
        url
    }

    #[test]
    fn a_whole_answer_comes_back() {
        let url = serve(b"hello".to_vec(), Duration::ZERO);
        let response = get(&url, &[], Duration::from_secs(5), Duration::from_secs(30), 1024).unwrap();
        assert_eq!((response.status, response.body.as_slice()), (200, b"hello".as_slice()));
    }

    #[test]
    fn the_path_and_query_of_the_address_are_asked_for() {
        // A server that answers with the request's first line.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap_or(0);
            let line = request[..read].split(|byte| *byte == b'\r').next().unwrap_or_default().to_vec();
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", line.len());
            let _ = stream.write_all(&line);
        });
        let url = format!("http://127.0.0.1:{port}/repos/releases?per_page=1");
        let response = get(&url, &[], Duration::from_secs(5), Duration::from_secs(30), 1024).unwrap();
        assert_eq!(String::from_utf8_lossy(&response.body), "GET /repos/releases?per_page=1 HTTP/1.1");
    }

    #[test]
    fn a_server_that_sends_a_little_now_and_then_is_given_up_on() {
        let url = serve(vec![b'x'; 300], Duration::from_millis(100));
        let started = Instant::now();
        let error = get(&url, &[], Duration::from_secs(5), Duration::from_secs(2), 1024).err().unwrap();
        assert!(error.contains("took longer than 2 seconds"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
    }
}
