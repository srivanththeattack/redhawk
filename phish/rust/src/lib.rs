//! Rust hot paths for RedHawk Phish.
//!
//! These replace the per-response Go regex work in evilginx2's proxy:
//! `patchUrls` (two large URL scans over every body, query value and POST
//! field) and `injectJavascriptIntoBody` (two regex compiles per HTML
//! response). The URL patterns are copied verbatim from upstream
//! `core/http_proxy.go` and compiled once per process.

use regex::bytes::{Regex, RegexBuilder};
use std::sync::OnceLock;

const URL_WITH_SCHEME: &str = include_str!("url_with_scheme.regex");
const URL_WITHOUT_SCHEME: &str = include_str!("url_without_scheme.regex");

#[repr(C)]
pub struct RhBuf {
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
}

// unicode(false) keeps \b ASCII, matching Go RE2 (Unicode \b would skip hosts
// glued to non-ASCII text, e.g. `続けるhttps://host/`).
fn url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        RegexBuilder::new(URL_WITH_SCHEME)
            .unicode(false)
            .build()
            .expect("url regex")
    })
}

fn url_ns_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        RegexBuilder::new(URL_WITHOUT_SCHEME)
            .unicode(false)
            .build()
            .expect("url regex")
    })
}

fn into_buf(v: Vec<u8>) -> RhBuf {
    let mut v = std::mem::ManuallyDrop::new(v);
    RhBuf {
        ptr: v.as_mut_ptr(),
        len: v.len(),
        cap: v.capacity(),
    }
}

unsafe fn as_slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
}

/// Free a buffer returned by `rh_patch_urls`/`rh_inject_js`.
///
/// # Safety
/// `ptr`, `len` and `cap` must come from an `RhBuf` returned by this library
/// and must not have been freed already.
#[no_mangle]
pub unsafe extern "C" fn rh_free(ptr: *mut u8, len: usize, cap: usize) {
    if !ptr.is_null() {
        drop(Vec::from_raw_parts(ptr, len, cap));
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

fn replace_first(hay: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    match find(hay, from) {
        Some(pos) => {
            let mut out = Vec::with_capacity(hay.len() - from.len() + to.len());
            out.extend_from_slice(&hay[..pos]);
            out.extend_from_slice(to);
            out.extend_from_slice(&hay[pos + from.len()..]);
            out
        }
        None => hay.to_vec(),
    }
}

fn replace_matches(re: &Regex, hay: &[u8], mut f: impl FnMut(&[u8]) -> Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(hay.len());
    let mut last = 0;
    for m in re.find_iter(hay) {
        out.extend_from_slice(&hay[last..m.start()]);
        out.extend_from_slice(&f(m.as_bytes()));
        last = m.end();
    }
    out.extend_from_slice(&hay[last..]);
    out
}

fn parse_pairs(raw: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    raw.split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let tab = line.iter().position(|&b| b == b'\t')?;
            Some((line[..tab].to_vec(), line[tab + 1..].to_vec()))
        })
        .collect()
}

/// Mirror of `HttpProxy.patchUrls`: scheme URLs replace their host only when it
/// matches a `from` host (case-insensitively, preserving the original case in
/// the body); scheme-less domain matches replace the first `from` occurrence
/// when the match does not already contain the target.
fn patch_urls(body: &[u8], pairs: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    if pairs.is_empty() {
        return body.to_vec();
    }
    let pass1 = replace_matches(url_re(), body, |s_url| {
        let prefix = if s_url.starts_with(b"http://") {
            7
        } else if s_url.starts_with(b"https://") {
            8
        } else {
            return s_url.to_vec();
        };
        let host = &s_url[prefix..];
        let host_lc = host.to_ascii_lowercase();
        for (from, to) in pairs {
            if host_lc == from[..] {
                return replace_first(s_url, host, to);
            }
        }
        s_url.to_vec()
    });
    replace_matches(url_ns_re(), &pass1, |s_url| {
        for (from, to) in pairs {
            if find(s_url, from).is_some() && find(s_url, to).is_none() {
                return replace_first(s_url, from, to);
            }
        }
        s_url.to_vec()
    })
}

fn find_ci(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() || from >= hay.len() {
        return None;
    }
    let mut i = from;
    while i + needle.len() <= hay.len() {
        if hay[i].eq_ignore_ascii_case(&needle[0])
            && hay[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Mirrors Go's `(?i)<script.*nonce=['"]([^'"]*)`: the first `<script` line
/// with a quoted `nonce=`, taking the last such `nonce=` on that line (greedy
/// `.*`); the value runs to the next quote and may span lines.
fn find_nonce(body: &[u8]) -> Option<Vec<u8>> {
    let mut from = 0;
    while let Some(pos) = find_ci(body, b"<script", from) {
        let line_end = body[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| pos + i)
            .unwrap_or(body.len());
        let mut found: Option<usize> = None;
        let mut p = pos + 7;
        while let Some(n) = find_ci(&body[..line_end], b"nonce=", p) {
            let q = n + 6;
            if q < line_end && (body[q] == b'\'' || body[q] == b'"') {
                found = Some(q);
            }
            p = n + 6;
        }
        if let Some(q) = found {
            let mut end = q + 1;
            while end < body.len() && body[end] != b'\'' && body[end] != b'"' {
                end += 1;
            }
            return Some(body[q + 1..end].to_vec());
        }
        from = pos + 7;
    }
    None
}

/// Replace every `</body>` (case-insensitive, whitespace allowed around the
/// slash and name) with `inject` followed by the matched closing tag.
fn inject_before_body_close(body: &[u8], inject: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + inject.len());
    let mut last = 0;
    let mut i = 0;
    while i < body.len() {
        if body[i] == b'<' {
            let mut j = i + 1;
            while j < body.len() && body[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < body.len() && body[j] == b'/' {
                let k = j + 1;
                if k + 4 <= body.len() && body[k..k + 4].eq_ignore_ascii_case(b"body") {
                    let mut m = k + 4;
                    while m < body.len() && body[m].is_ascii_whitespace() {
                        m += 1;
                    }
                    if m < body.len() && body[m] == b'>' {
                        out.extend_from_slice(&body[last..i]);
                        out.extend_from_slice(inject);
                        out.extend_from_slice(&body[i..=m]);
                        last = m + 1;
                        i = m + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    out.extend_from_slice(&body[last..]);
    out
}

fn inject_js(body: &[u8], script: &[u8], src_url: &[u8]) -> Vec<u8> {
    if script.is_empty() && src_url.is_empty() {
        return body.to_vec();
    }
    let mut tag = Vec::with_capacity(64 + script.len() + src_url.len());
    tag.extend_from_slice(b"<script");
    if let Some(nonce) = find_nonce(body) {
        tag.extend_from_slice(b" nonce=\"");
        tag.extend_from_slice(&nonce);
        tag.push(b'"');
    }
    if !script.is_empty() {
        tag.push(b'>');
        tag.extend_from_slice(script);
        tag.extend_from_slice(b"</script>\n");
    } else {
        tag.extend_from_slice(b" type=\"application/javascript\" src=\"");
        tag.extend_from_slice(src_url);
        tag.extend_from_slice(b"\"></script>\n");
    }
    inject_before_body_close(body, &tag)
}

/// # Safety
/// `body`/`pairs` must be valid for `body_len`/`pairs_len` bytes (or null with
/// length 0). Free the result with `rh_free`.
#[no_mangle]
pub unsafe extern "C" fn rh_patch_urls(
    body: *const u8,
    body_len: usize,
    pairs: *const u8,
    pairs_len: usize,
) -> RhBuf {
    let body = as_slice(body, body_len);
    let pairs = parse_pairs(as_slice(pairs, pairs_len));
    into_buf(patch_urls(body, &pairs))
}

/// # Safety
/// All pointers must be valid for their lengths (or null with length 0). Free
/// the result with `rh_free`.
#[no_mangle]
pub unsafe extern "C" fn rh_inject_js(
    body: *const u8,
    body_len: usize,
    script: *const u8,
    script_len: usize,
    src_url: *const u8,
    src_url_len: usize,
) -> RhBuf {
    let body = as_slice(body, body_len);
    let script = as_slice(script, script_len);
    let src_url = as_slice(src_url, src_url_len);
    into_buf(inject_js(body, script, src_url))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(items: &[(&str, &str)]) -> Vec<(Vec<u8>, Vec<u8>)> {
        items
            .iter()
            .map(|(a, b)| (a.as_bytes().to_vec(), b.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn rewrites_scheme_and_bare_hosts() {
        let p = pairs(&[("phish.example.com", "login.example.com")]);
        let body = b"<a href=\"https://phish.example.com/x\">phish.example.com</a> https://other.com";
        let out = patch_urls(body, &p);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<a href=\"https://login.example.com/x\">login.example.com</a> https://other.com"
        );
    }

    #[test]
    fn preserves_case_of_url_host() {
        let p = pairs(&[("phish.example.com", "login.example.com")]);
        let out = patch_urls(b"https://PHISH.example.com/a", &p);
        assert_eq!(out, b"https://login.example.com/a");
    }

    #[test]
    fn longest_host_wins() {
        let p = pairs(&[
            ("a.phish.example.com", "a.orig.com"),
            ("phish.example.com", "orig.com"),
        ]);
        let out = patch_urls(b"https://a.phish.example.com/ https://phish.example.com/", &p);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "https://a.orig.com/ https://orig.com/"
        );
    }

    #[test]
    fn injects_before_body_with_nonce() {
        let body = b"<html><head><script nonce=\"abc123\" src=x></script></head><body>hi</body></html>";
        let out = inject_js(body, b"", b"/s/sess.js");
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(
            "<script nonce=\"abc123\" type=\"application/javascript\" src=\"/s/sess.js\"></script>\n</body>"
        ));
    }

    #[test]
    fn injects_inline_script_literally() {
        let body = b"<html><BODY>hi</body></BODY ></html>";
        let out = inject_js(body, b"var a='$1';", b"");
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "<html><BODY>hi<script>var a='$1';</script>\n</body><script>var a='$1';</script>\n</BODY ></html>"
        );
    }

    #[test]
    fn rewrites_host_after_non_ascii() {
        let p = pairs(&[("phish.example.com", "login.example.com")]);
        let out = patch_urls("続けるhttps://phish.example.com/x caféphish.example.com".as_bytes(), &p);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "続けるhttps://login.example.com/x cafélogin.example.com"
        );
    }

    #[test]
    fn nonce_is_last_on_first_script_line() {
        let body = b"<script data-nonce=\"x\" nonce=\"real\"></script><script nonce=\"B\"></script></body>";
        let text = String::from_utf8(inject_js(body, b"", b"/s/a.js")).unwrap();
        assert!(text.contains("<script nonce=\"B\" type=\"application/javascript\" src=\"/s/a.js\">"));
    }

    #[test]
    fn nonce_value_may_span_lines() {
        let body = b"<script nonce=\"a\nb\"></script></body>";
        let text = String::from_utf8(inject_js(body, b"", b"/s/a.js")).unwrap();
        assert!(text.contains("<script nonce=\"a\nb\" type=\"application/javascript\""));
    }

    #[test]
    fn inject_noop_when_empty() {
        assert_eq!(inject_js(b"x", b"", b""), b"x");
    }
}
