#!/bin/sh
# Rebuild the embedded Windows loader stubs (requires MinGW-w64 cross compilers).
set -eu
cd "$(dirname "$0")"
OUT=../src
i686-w64-mingw32-gcc -O2 -s -o "$OUT/stub_x86.exe" stub_x86.c
i686-w64-mingw32-gcc -O2 -s -o "$OUT/stub_service_x86.exe" stub_service.c
i686-w64-mingw32-gcc -O2 -s -shared -o "$OUT/stub_dll_x86.dll" stub_dll.c
x86_64-w64-mingw32-gcc -O2 -s -o "$OUT/stub_service_x64.exe" stub_service.c
x86_64-w64-mingw32-gcc -O2 -s -shared -o "$OUT/stub_dll_x64.dll" stub_dll.c
