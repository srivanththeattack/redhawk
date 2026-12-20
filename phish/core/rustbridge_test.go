package core

import (
	"net/url"
	"os"
	"regexp"
	"sort"
	"strings"
	"testing"
)

func loadPattern(t *testing.T, name string) string {
	t.Helper()
	b, err := os.ReadFile("../rust/src/" + name)
	if err != nil {
		t.Fatalf("read %s: %v", name, err)
	}
	return string(b)
}

// referencePatchUrls is the original Go implementation, kept to check that the
// Rust rewrite produces identical output.
func referencePatchUrls(t *testing.T, body []byte, pairs []hostPair) []byte {
	reURL := regexp.MustCompile(loadPattern(t, "url_with_scheme.regex"))
	reNS := regexp.MustCompile(loadPattern(t, "url_without_scheme.regex"))
	subMap := map[string]string{}
	var hosts []string
	for _, p := range pairs {
		hosts = append(hosts, p.from)
		subMap[p.from] = p.to
	}
	sort.Slice(hosts, func(i, j int) bool { return len(hosts[i]) > len(hosts[j]) })
	body = []byte(reURL.ReplaceAllStringFunc(string(body), func(sURL string) string {
		u, err := url.Parse(sURL)
		if err == nil {
			for _, h := range hosts {
				if strings.ToLower(u.Host) == h {
					sURL = strings.Replace(sURL, u.Host, subMap[h], 1)
					break
				}
			}
		}
		return sURL
	}))
	body = []byte(reNS.ReplaceAllStringFunc(string(body), func(sURL string) string {
		for _, h := range hosts {
			if strings.Contains(sURL, h) && !strings.Contains(sURL, subMap[h]) {
				sURL = strings.Replace(sURL, h, subMap[h], 1)
				break
			}
		}
		return sURL
	}))
	return body
}

func TestRustPatchUrlsMatchesReference(t *testing.T) {
	pairs := []hostPair{
		{from: "a.phish.example.com", to: "a.orig.com"},
		{from: "phish.example.com", to: "orig.com"},
		{from: "1.2.3.4", to: "phish.example.com"},
	}
	bodies := []string{
		`<a href="https://phish.example.com/login?next=https%3A%2F%2Fphish.example.com">x</a>`,
		`<a href="https://a.phish.example.com/x">a.phish.example.com</a>`,
		`<a href="https://PHISH.example.com/x">PHISH.example.com</a>`,
		`{"url":"https://phish.example.com/api","cdn":"https://cdn.phish.example.com/x"}`,
		`<script>var h="phish.example.com"; var i="http://1.2.3.4/x";</script>`,
		`plain text, no urls`,
		`続けるhttps://phish.example.com/x caféphish.example.com`,
		`<p>https://phish.example.com/ÿþ</p>`,
		``,
	}
	for _, body := range bodies {
		got := rustPatchUrls([]byte(body), pairs)
		want := referencePatchUrls(t, []byte(body), pairs)
		if string(got) != string(want) {
			t.Errorf("body %q\n got: %q\nwant: %q", body, got, want)
		}
	}
}

func TestRustPatchUrlsEmptyPairs(t *testing.T) {
	in := []byte("https://phish.example.com")
	out := rustPatchUrls(in, nil)
	if string(out) != string(in) {
		t.Fatalf("got %q", out)
	}
}

func TestRegexPatternsAreVerbatim(t *testing.T) {
	for _, name := range []string{"url_with_scheme.regex", "url_without_scheme.regex"} {
		pat := loadPattern(t, name)
		if pat == "" || strings.TrimSpace(pat) != pat {
			t.Fatalf("%s has leading/trailing whitespace", name)
		}
	}
}

func TestRustInjectJSParity(t *testing.T) {
	cases := []struct {
		body, script, src string
	}{
		{`<html><head><script nonce="n1"></script></head><body>x</body></html>`, "", "/s/sid.js"},
		{`<html><body>x</body></html>`, "", "/s/sid.js"},
		{`<HTML><BODY>x</body></BODY></HTML>`, "", "/s/a.js"},
		{`<html><body>x</body></html>`, "var a=1;", ""},
		{`<script data-nonce="x" nonce="real"></script></body>`, "", "/s/a.js"},
		{`<script nonce="A"></script><script nonce="B"></script></body>`, "", "/s/a.js"},
		{`<script nonce="a
b"></script></body>`, "", "/s/a.js"},
		{`no body tag`, "", "/s/a.js"},
		{`<html><body>x</body></html>`, "", ""},
	}
	for _, c := range cases {
		got := string(rustInjectJS([]byte(c.body), c.script, c.src))
		// Reference: old regex behavior for inputs without '$' in the script.
		nonceRe := regexp.MustCompile(`(?i)<script.*nonce=['"]([^'"]*)`)
		bodyRe := regexp.MustCompile(`(?i)(<\s*/body\s*>)`)
		nonce := ""
		if m := nonceRe.FindStringSubmatch(c.body); m != nil {
			nonce = " nonce=\"" + m[1] + "\""
		}
		var inject string
		if c.script != "" {
			inject = "<script" + nonce + ">" + c.script + "</script>\n${1}"
		} else if c.src != "" {
			inject = "<script" + nonce + " type=\"application/javascript\" src=\"" + c.src + "\"></script>\n${1}"
		}
		want := c.body
		if inject != "" {
			want = bodyRe.ReplaceAllString(c.body, inject)
		}
		if got != want {
			t.Errorf("body %q script %q src %q\n got: %q\nwant: %q", c.body, c.script, c.src, got, want)
		}
	}
}

func TestRustInjectJSLiteralDollar(t *testing.T) {
	got := string(rustInjectJS([]byte("<body></body>"), "var a='$1';", ""))
	if !strings.Contains(got, "var a='$1';") {
		t.Fatalf("script was expanded: %q", got)
	}
}

func BenchmarkPatchUrlsRust(b *testing.B) {
	pairs := []hostPair{{from: "phish.example.com", to: "orig.example.com"}}
	body := []byte(strings.Repeat(`<a href="https://phish.example.com/a/b?c=d">https://phish.example.com/a</a> `, 200))
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		_ = rustPatchUrls(body, pairs)
	}
}

func BenchmarkPatchUrlsGoReference(b *testing.B) {
	reURL := regexp.MustCompile(loadPatternBench("url_with_scheme.regex"))
	reNS := regexp.MustCompile(loadPatternBench("url_without_scheme.regex"))
	body := []byte(strings.Repeat(`<a href="https://phish.example.com/a/b?c=d">https://phish.example.com/a</a> `, 200))
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		out := []byte(reURL.ReplaceAllStringFunc(string(body), func(sURL string) string {
			u, err := url.Parse(sURL)
			if err == nil && strings.ToLower(u.Host) == "phish.example.com" {
				return strings.Replace(sURL, u.Host, "orig.example.com", 1)
			}
			return sURL
		}))
		_ = reNS.ReplaceAllString(string(out), "")
	}
}

func loadPatternBench(name string) string {
	b, _ := os.ReadFile("../rust/src/" + name)
	return string(b)
}
