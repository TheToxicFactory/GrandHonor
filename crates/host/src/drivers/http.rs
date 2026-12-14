use grandhonor_core::url_guard::validate_redirect_url;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use url::Url;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows_core::{HSTRING, PCWSTR};

pub const MAX_PACKAGE_SIZE: u64 = 2 * 1024 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

struct WinHttpHandle(*mut std::ffi::c_void);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

pub struct HttpResponseData {
    pub status: u16,
    pub body: Vec<u8>,
    /// GitHub API `X-RateLimit-Reset` (Unix seconds), when the server sent it.
    pub rate_limit_reset: Option<u64>,
}

/// A response header by name (WINHTTP_QUERY_CUSTOM), for small values.
fn query_custom_header(req: &WinHttpHandle, name: &str) -> Option<String> {
    let name_h = HSTRING::from(name);
    let mut buf = [0u16; 128];
    let mut len = (buf.len() * 2) as u32;
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            windows::Win32::Networking::WinHttp::WINHTTP_QUERY_CUSTOM,
            &name_h,
            Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]).trim().to_string())
}

fn open_session(timeout_ms: i32) -> Result<WinHttpHandle, String> {
    let ua = HSTRING::from(concat!("GrandHonor/", env!("CARGO_PKG_VERSION")));
    let raw = unsafe {
        WinHttpOpen(
            &ua,
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if raw.is_null() {
        return Err("WinHttpOpen failed".to_string());
    }
    let session = WinHttpHandle(raw);
    unsafe {
        WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)
            .map_err(|e| format!("WinHttpSetTimeouts failed: {e}"))?;
    }
    Ok(session)
}

fn open_request(
    session: &WinHttpHandle,
    method: &str,
    url: &Url,
    disable_redirects: bool,
) -> Result<(WinHttpHandle, WinHttpHandle), String> {
    let host = url.host_str().ok_or(grandhonor_core::locale::t("В адресе нет сервера", "Missing URL host", "地址中缺少服务器"))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let host_h = HSTRING::from(host);
    let conn_raw = unsafe { WinHttpConnect(session.0, &host_h, port, 0) };
    if conn_raw.is_null() {
        return Err(format!("WinHttpConnect({host}) failed"));
    }
    let conn = WinHttpHandle(conn_raw);

    let mut path_and_query = url.path().to_string();
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    if let Some(q) = url.query() {
        path_and_query.push('?');
        path_and_query.push_str(q);
    }

    let verb_h = HSTRING::from(method);
    let path_h = HSTRING::from(path_and_query);
    let flags = if url.scheme() == "https" {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    let req_raw = unsafe {
        WinHttpOpenRequest(
            conn.0,
            &verb_h,
            &path_h,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    };
    if req_raw.is_null() {
        return Err("WinHttpOpenRequest failed".to_string());
    }
    let req = WinHttpHandle(req_raw);

    if disable_redirects {
        let val = WINHTTP_DISABLE_REDIRECTS.to_le_bytes();
        unsafe { WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&val)) }
            .map_err(|e| format!("Failed to disable HTTP redirects: {e}"))?;
    }

    Ok((conn, req))
}

fn query_status_code(req: &WinHttpHandle) -> Result<u16, String> {
    let mut code = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut u32 as *mut std::ffi::c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .map_err(|e| format!("WinHttpQueryHeaders(status) failed: {e}"))?;
    Ok(code as u16)
}

fn query_content_length(req: &WinHttpHandle) -> Option<u64> {
    let mut buf = [0u16; 64];
    let mut len = (buf.len() * 2) as u32;
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_CONTENT_LENGTH,
            PCWSTR::null(),
            Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let wchars = (len as usize) / 2;
    String::from_utf16_lossy(&buf[..wchars])
        .trim()
        .parse::<u64>()
        .ok()
}

fn query_location_header(req: &WinHttpHandle) -> Option<String> {
    let mut len = 0u32;
    let _ = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            None,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if len < 2 || len > 16384 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2)];
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let count = (len as usize / 2).min(buf.len());
    Some(
        String::from_utf16_lossy(&buf[..count])
            .trim_end_matches('\0')
            .to_string(),
    )
}

/// Transport failures worth another try (the HONOR CDNs drop connections now and then):
/// invalid server response, connection reset/aborted, timeout, cannot connect, name not resolved.
fn is_transient(err: &str) -> bool {
    ["0x80072F78", "0x80072EFE", "0x80072EFF", "0x80072EE2", "0x80072EFD", "0x80072EE7"]
        .iter()
        .any(|code| err.contains(code))
}

/// Runs `op` up to three times, waiting 1.5 s and then 4 s after a transient transport error.
fn with_retries<T>(what: &str, op: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    retry_if(what, op, |_| false)
}

fn retry_if<T>(what: &str, mut op: impl FnMut() -> Result<T, String>, temporary: impl Fn(&T) -> bool) -> Result<T, String> {
    let mut attempt = 0;
    loop {
        let result = op();
        let retry = match &result {
            Ok(value) => temporary(value),
            Err(error) => is_transient(error),
        };
        if !retry || attempt >= 2 {
            return result;
        }
        attempt += 1;
        let reason = result.as_ref().err().map(String::as_str).unwrap_or("temporary HTTP status");
        crate::log::info(&format!("{what}: {reason}; retry {attempt} of 2"));
        std::thread::sleep(std::time::Duration::from_millis(if attempt == 1 { 1_500 } else { 4_000 }));
    }
}

pub fn get_text(url_str: &str, timeout_ms: i32) -> Result<HttpResponseData, String> {
    with_retries("GET", || get_text_once(url_str, timeout_ms))
}

/// An explicit connectivity test, with one fixed HTTPS destination and no redirects or retries.
pub(crate) fn probe_internet() -> Result<(), String> {
    let url = Url::parse("https://www.microsoft.com/").map_err(|error| error.to_string())?;
    let session = open_session(1_500)?;
    let (_connection, request) = open_request(&session, "HEAD", &url, true)?;
    unsafe {
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(|error| error.to_string())?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|error| error.to_string())?;
    }
    let status = query_status_code(&request)?;
    if (200..400).contains(&status) {
        Ok(())
    } else {
        Err(format!("HTTP {status}"))
    }
}

pub(crate) fn get_text_once(url_str: &str, timeout_ms: i32) -> Result<HttpResponseData, String> {
    let url = Url::parse(url_str).map_err(|e| e.to_string())?;
    let session = open_session(timeout_ms)?;
    let mut current = url;
    // Redirects are followed by hand, at most MAX_REDIRECTS, each checked against the HONOR or
    // GitHub rules: WinHTTP's own redirect handling does not check the destination host.
    for _ in 0..=MAX_REDIRECTS {
        let (_conn, req) = open_request(&session, "GET", &current, true)?;
        unsafe {
            WinHttpSendRequest(req.0, None, None, 0, 0, 0)
                .map_err(|e| format!("WinHttpSendRequest failed: {e}"))?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut())
                .map_err(|e| format!("WinHttpReceiveResponse failed: {e}"))?;
        }
        let status = query_status_code(&req)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = query_location_header(&req).ok_or(grandhonor_core::locale::t("Сервер перенаправил запрос без нового адреса.", "The server redirected without a Location header.", "服务器重定向时未提供新地址。"))?;
            current = validate_redirect_url(&current, &location)
                .or_else(|| grandhonor_core::url_guard::validate_update_redirect(&current, &location))
                .ok_or(grandhonor_core::locale::t("Сервер перенаправил запрос на недоверенный адрес.", "The server redirected outside the trusted HTTPS sources.", "服务器重定向到了不受信任的地址。"))?;
            continue;
        }
        let rate_limit_reset = query_custom_header(&req, "X-RateLimit-Reset").and_then(|v| v.parse().ok());
        let body = read_all_bytes(&req, 32 * 1024 * 1024)?;
        return Ok(HttpResponseData { status, body, rate_limit_reset });
    }
    Err(grandhonor_core::locale::t("Слишком много перенаправлений.", "Too many redirects.", "重定向次数过多。").to_string())
}

pub fn post_json(url_str: &str, json_body: &[u8], timeout_ms: i32) -> Result<HttpResponseData, String> {
    with_retries("POST", || post_json_once(url_str, json_body, timeout_ms))
}

fn post_json_once(url_str: &str, json_body: &[u8], timeout_ms: i32) -> Result<HttpResponseData, String> {
    let url = Url::parse(url_str).map_err(|e| e.to_string())?;
    let session = open_session(timeout_ms)?;
    // No redirects for POST: the body carries device details and must reach only this host.
    let (_conn, req) = open_request(&session, "POST", &url, true)?;
    let headers: Vec<u16> = "Content-Type: application/json; charset=utf-8\r\n"
        .encode_utf16()
        .collect();
    unsafe {
        WinHttpSendRequest(
            req.0,
            Some(&headers),
            Some(json_body.as_ptr() as *const std::ffi::c_void),
            json_body.len() as u32,
            json_body.len() as u32,
            0,
        )
        .map_err(|e| format!("WinHttpSendRequest(POST) failed: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse(POST) failed: {e}"))?;
    }
    let status = query_status_code(&req)?;
    let body = read_all_bytes(&req, 32 * 1024 * 1024)?;
    Ok(HttpResponseData { status, body, rate_limit_reset: None })
}

pub fn head_package(url: &Url, timeout_ms: i32) -> Result<Option<(u16, Option<u64>)>, String> {
    probe_with_retries(|| head_once(url, timeout_ms))
}

// None denotes a rejected redirect. Never infer trust from translated diagnostics.
fn probe_with_retries(probe: impl FnMut() -> Result<Option<(u16, Option<u64>)>, String>)
    -> Result<Option<(u16, Option<u64>)>, String>
{
    retry_if("HEAD", probe, |response| matches!(response, Some((408 | 502 | 503 | 504, _))))
}

#[test]
fn availability_retries_only_temporary_failures() {
    let mut calls = 0;
    let result = with_retries("HEAD", || {
        calls += 1;
        if calls == 1 { Err("0x80072EE2".into()) } else { Ok(200) }
    });
    assert_eq!((calls, result), (2, Ok(200)));
    calls = 0;
    let result: Result<(), String> = with_retries("HEAD", || {
        calls += 1;
        Err("invalid redirect".into())
    });
    assert!(result.is_err());
    assert_eq!(calls, 1);
    let mut responses = [Some((503, None)), Some((200, Some(21)))].into_iter();
    assert_eq!(probe_with_retries(|| Ok(responses.next().unwrap())), Ok(Some((200, Some(21)))));
    assert_eq!(probe_with_retries(|| Ok(None)), Ok(None));
}

fn head_once(url: &Url, timeout_ms: i32) -> Result<Option<(u16, Option<u64>)>, String> {
    let session = open_session(timeout_ms)?;
    let mut current = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let (_conn, req) = open_request(&session, "HEAD", &current, true)?;
        unsafe {
            WinHttpSendRequest(req.0, None, None, 0, 0, 0)
                .map_err(|e| format!("WinHttpSendRequest(HEAD) failed: {e}"))?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut())
                .map_err(|e| format!("WinHttpReceiveResponse(HEAD) failed: {e}"))?;
        }
        let status = query_status_code(&req)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let Some(next) = query_location_header(&req)
                .and_then(|location| validate_redirect_url(&current, &location)) else {
                return Ok(None);
            };
            current = next;
            continue;
        }
        return Ok(Some((status, (status == 200).then(|| query_content_length(&req)).flatten())));
    }
    Ok(None)
}

pub fn download_package_to_file(
    url: &Url,
    dest: &Path,
    expected_size: u64,
    timeout_ms: i32,
) -> Result<u16, String> {
    download_to_file_with(url, dest, expected_size, timeout_ms, validate_redirect_url)
}

/// Downloads with manual redirects, each checked by `allow_redirect` (HONOR or GitHub rules).
/// A dropped connection restarts the download (up to three attempts).
pub fn download_to_file_with(
    url: &Url,
    dest: &Path,
    expected_size: u64,
    timeout_ms: i32,
    allow_redirect: fn(&Url, &str) -> Option<Url>,
) -> Result<u16, String> {
    with_retries("Download", || download_once(url, dest, expected_size, timeout_ms, allow_redirect))
}

fn download_once(
    url: &Url,
    dest: &Path,
    expected_size: u64,
    timeout_ms: i32,
    allow_redirect: fn(&Url, &str) -> Option<Url>,
) -> Result<u16, String> {
    if expected_size > MAX_PACKAGE_SIZE {
        return Err(grandhonor_core::locale::t("Пакет драйвера слишком большой.", "The driver package is too large.", "驱动程序包过大。").to_string());
    }
    let session = open_session(timeout_ms)?;
    let mut current = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let (_conn, req) = open_request(&session, "GET", &current, true)?;
        unsafe {
            WinHttpSendRequest(req.0, None, None, 0, 0, 0)
                .map_err(|e| format!("WinHttpSendRequest(GET) failed: {e}"))?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut())
                .map_err(|e| format!("WinHttpReceiveResponse(GET) failed: {e}"))?;
        }
        let status = query_status_code(&req)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = query_location_header(&req)
                .ok_or(grandhonor_core::locale::t("Загрузка драйвера перенаправлена без нового адреса.", "The driver package redirected without a Location header.", "驱动程序下载重定向时未提供新地址。"))?;
            current = allow_redirect(&current, &location)
                .ok_or(grandhonor_core::locale::t("Загрузка перенаправлена на недоверенный адрес.", "The download redirected outside the trusted HTTPS sources.", "下载被重定向到不受信任的地址。"))?;
            continue;
        }
        if status >= 400 {
            return Ok(status);
        }
        if let Some(total) = query_content_length(&req)
            && total > MAX_PACKAGE_SIZE
        {
            return Err(grandhonor_core::locale::t("Пакет драйвера слишком большой.", "The driver package is too large.", "驱动程序包过大。").to_string());
        }
        let mut file = File::create(dest).map_err(|e| e.to_string())?;
        let mut written = 0u64;
        let mut buf = vec![0u8; 65_536];
        loop {
            let mut available = 0u32;
            unsafe { WinHttpQueryDataAvailable(req.0, &mut available) }
                .map_err(|e| format!("WinHttpQueryDataAvailable failed: {e}"))?;
            if available == 0 {
                break;
            }
            let to_read = (available as usize).min(buf.len()) as u32;
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr() as *mut std::ffi::c_void,
                    to_read,
                    &mut read,
                )
            }
            .map_err(|e| format!("WinHttpReadData failed: {e}"))?;
            if read == 0 {
                break;
            }
            written += read as u64;
            if written > MAX_PACKAGE_SIZE {
                return Err(grandhonor_core::locale::t("Пакет драйвера превысил допустимый размер.", "The driver package exceeded the download limit.", "驱动程序包超过了下载上限。").to_string());
            }
            file.write_all(&buf[..read as usize])
                .map_err(|e| e.to_string())?;
        }
        file.flush().map_err(|e| e.to_string())?;
        return Ok(status);
    }
    Err(grandhonor_core::locale::t("Слишком много перенаправлений при загрузке драйвера.", "Too many driver package redirects.", "驱动程序下载重定向次数过多。").to_string())
}

fn read_all_bytes(req: &WinHttpHandle, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buf = [0u8; 32_768];
    loop {
        let mut available = 0u32;
        unsafe { WinHttpQueryDataAvailable(req.0, &mut available) }
            .map_err(|e| format!("WinHttpQueryDataAvailable failed: {e}"))?;
        if available == 0 {
            break;
        }
        let to_read = (available as usize).min(buf.len()) as u32;
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(
                req.0,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
                to_read,
                &mut read,
            )
        }
        .map_err(|e| format!("WinHttpReadData failed: {e}"))?;
        if read == 0 {
            break;
        }
        if out.len() + read as usize > max_bytes {
            return Err(grandhonor_core::locale::t("Ответ сервера слишком большой.", "Response body exceeded memory limit.", "服务器响应过大。").to_string());
        }
        out.extend_from_slice(&buf[..read as usize]);
    }
    Ok(out)
}
