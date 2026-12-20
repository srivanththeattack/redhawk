package core

/*
#cgo CFLAGS: -I${SRCDIR}/../rust/include
#cgo LDFLAGS: -L"${SRCDIR}/../rust/target/release" -lphishcore
#cgo windows LDFLAGS: -lsynchronization -lws2_32 -luserenv -lbcrypt -lntdll
#cgo linux LDFLAGS: -lm -ldl -lpthread
#cgo darwin LDFLAGS: -lm -ldl -lpthread
#include <stdlib.h>
#include "phishcore.h"
*/
import "C"

import (
	"math"
	"unsafe"
)

// hostPair is one host substitution passed to the Rust body rewriter.
type hostPair struct {
	from string
	to   string
}

func bytePtr(b []byte) *C.uint8_t {
	if len(b) == 0 {
		return nil
	}
	return (*C.uint8_t)(unsafe.Pointer(&b[0]))
}

func takeBuf(buf C.RhBuf) []byte {
	var out []byte
	if buf.len > 0 && buf.len <= math.MaxInt32 {
		out = C.GoBytes(unsafe.Pointer(buf.ptr), C.int(buf.len))
	}
	C.rh_free(buf.ptr, buf.len, buf.cap)
	return out
}

// rustPatchUrls runs the two-pass phishlet URL rewrite in Rust. pairs must be
// ordered longest-from first; hostnames never contain tabs or newlines.
func rustPatchUrls(body []byte, pairs []hostPair) []byte {
	if len(pairs) == 0 {
		return body
	}
	var encoded []byte
	for _, p := range pairs {
		encoded = append(encoded, p.from...)
		encoded = append(encoded, '\t')
		encoded = append(encoded, p.to...)
		encoded = append(encoded, '\n')
	}
	buf := C.rh_patch_urls(
		bytePtr(body), C.size_t(len(body)),
		bytePtr(encoded), C.size_t(len(encoded)),
	)
	return takeBuf(buf)
}

// rustInjectJS inserts the script tag before every </body> in Rust, copying
// any <script nonce="..."> nonce and treating script bytes literally.
func rustInjectJS(body []byte, script string, srcURL string) []byte {
	scriptBytes := []byte(script)
	srcBytes := []byte(srcURL)
	buf := C.rh_inject_js(
		bytePtr(body), C.size_t(len(body)),
		bytePtr(scriptBytes), C.size_t(len(scriptBytes)),
		bytePtr(srcBytes), C.size_t(len(srcBytes)),
	)
	return takeBuf(buf)
}
