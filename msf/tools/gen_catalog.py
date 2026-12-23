#!/usr/bin/env python3
"""Build msf/src/catalog.rs + msf/tests/vectors.json from the upstream oracle.

Input: singles_full.json produced inside Kali with the Metasploit 6.5.9 Ruby
runtime (module metadata + 5 raw-generation oracle runs per payload).
Every generated payload spec is re-verified against all 5 oracle runs here;
if a spec does not reproduce the oracle bytes exactly, the payload is
downgraded to Unsupported instead of being emitted.

Usage: python gen_catalog.py <singles_full.json> <msf crate dir>
"""

import base64
import ipaddress
import itertools
import json
import re
import sys
from pathlib import Path

DLL = "/mnt/c/Users/madhu/AppData/Local/Temp/opencode/msf-extract/dummy_dll.bin"
DS = "\x1f"  # text placeholder delimiter

NEW_EXIT = {
    "process": 0x689F64CD,
    "thread": 0xF031DB9B,
    "seh": 0x1D399CD0,
    "none": 0xF8E8D42E,
}
XPFW_EXIT = {
    "process": 0x73E2D87E,
    "thread": 0x60E0CEEF,
    "seh": 0x5F048AF0,
    "none": 0xF8E8D42E,
}

# rerun_fix.rb re-generated these with richer option vectors.
RERUN_CMDS = [
    "CMD_PLACEHOLDER_A",
    "id",
    "echo hi there",
    "cmd /c whoami",
    "cat /etc/passwd",
]
RERUN_URLS = [
    "http://198.51.100.7:45679/URL_A",
    "http://10.11.12.13:8080/x",
    "https://203.0.113.200:1/y",
    "http://127.0.0.1:2/zz",
    "ftp://8.8.4.4:21/f",
]
RERUN_PATHS = ["/tmp/a", "/etc/passwd", "/a b/c", "/x", "/tmp/longpath"]
RERUN_DNS = ["aa.example", "b.example", "z.example", "q.example", "r.example"]
RERUN_TAGS = ["TAGa", "TAGb", "TAGc", "TAGd", "TAGe"]
RERUN_CMD_MODULES = {
    "windows/exec",
    "windows/x64/exec",
    "windows/aarch64/exec",
    "bsd/x64/exec",
    "osx/x64/exec",
    "osx/x64/shell_bind_tcp",
    "osx/x64/shell_reverse_tcp",
    "bsd/x64/shell_bind_tcp",
    "bsd/x64/shell_reverse_tcp",
    "osx/aarch64/exec",
    "osx/aarch64/shell_bind_tcp",
    "osx/aarch64/shell_reverse_tcp",
    "linux/armbe/shell_bind_tcp",
}
OUTPUT_OPTS = {
    "LHOST",
    "LPORT",
    "RHOST",
    "CPORT",
    "CMD",
    "EXITFUNC",
    "SHELL",
    "ARGV0",
    "TAG",
    "URL",
    "PATH",
    "USER",
    "PASS",
    "DLL",
    "DNSZONE",
    "HOSTNAME",
    "SCOPEID",
}


def base_vectors(v6):
    if v6:
        rows = [
            (
                "2001:db8::7",
                45678,
                "CMD_PLACEHOLDER_A",
                "process",
                "http://[2001:db8::7]:45679/URL_A",
                "/tmp/PATH_A",
                "aa.example",
                "TAGa",
            ),
            (
                "fd00::1",
                4444,
                "id",
                "thread",
                "http://[fd00::1]:8080/x",
                "/etc/passwd",
                "b.example",
                "TAGb",
            ),
            (
                "2001:db8:1:2:3::99",
                65535,
                "echo hi there",
                "seh",
                "https://[2001:db8:1:2:3::99]:1/y?z=1",
                "/a b/c",
                "z.example",
                "TAGc",
            ),
            ("::1", 1, "", "none", "http://[::1]:2/zz", "/x", "q.example", "TAGd"),
            (
                "fe80::1234:5678",
                31337,
                "cat /etc/passwd",
                "process",
                "ftp://[fe80::1234:5678]:21/f",
                "/tmp/t",
                "r.example",
                "TAGe",
            ),
        ]
    else:
        rows = [
            (
                "198.51.100.7",
                45678,
                "CMD_PLACEHOLDER_A",
                "process",
                "http://198.51.100.7:45679/URL_A",
                "/tmp/PATH_A",
                "aa.example",
                "TAGa",
            ),
            (
                "10.11.12.13",
                4444,
                "id",
                "thread",
                "http://10.11.12.13:8080/x",
                "/etc/passwd",
                "b.example",
                "TAGb",
            ),
            (
                "203.0.113.200",
                65535,
                "echo hi there",
                "seh",
                "https://203.0.113.200:1/y?z=1",
                "/a b/c",
                "z.example",
                "TAGc",
            ),
            (
                "127.0.0.1",
                1,
                "",
                "none",
                "http://127.0.0.1:2/zz",
                "/x",
                "q.example",
                "TAGd",
            ),
            (
                "8.8.4.4",
                31337,
                "cat /etc/passwd",
                "process",
                "ftp://8.8.4.4:21/f",
                "/tmp/t",
                "r.example",
                "TAGe",
            ),
        ]
    out = []
    for host, port, cmd, exitfunc, url, path, dns, tag in rows:
        out.append(
            dict(
                host=host,
                port=port,
                cmd=cmd,
                exitfunc=exitfunc,
                url=url,
                path=path,
                dns=dns,
                tag=tag,
                shell="/bin/sh",
                argv0="sh",
            )
        )
    return out


# rerun_fix.rb modules whose runs were replaced with the second pass vectors.
RERUN_MODULES = {
    "bsd/x64/exec",
    "bsd/x64/shell_bind_tcp",
    "bsd/x64/shell_reverse_tcp",
    "bsd/x86/shell_find_tag",
    "linux/armbe/shell_bind_tcp",
    "linux/armle/adduser",
    "linux/x86/adduser",
    "linux/x86/read_file",
    "linux/x86/shell_find_tag",
    "osx/aarch64/exec",
    "osx/aarch64/shell_bind_tcp",
    "osx/aarch64/shell_reverse_tcp",
    "osx/x64/shell_bind_tcp",
    "osx/x64/shell_find_tag",
    "osx/x64/shell_reverse_tcp",
    "windows/aarch64/exec",
    "windows/dns_txt_query_exec",
    "windows/download_exec",
    "windows/exec",
    "windows/messagebox",
    "windows/x64/download_exec",
    "windows/x64/exec",
    "windows/x64/messagebox",
}
RERUN_FIND_TAG = {
    "bsd/x86/shell_find_tag",
    "linux/x86/shell_find_tag",
    "osx/x64/shell_find_tag",
}
RERUN_USERS = ["userA", "userBB", "userCCC", "myuser", "userEEEEE"]
RERUN_PASSES = ["passA", "passBB", "passCCC", "secret", "passEEEEE"]
RERUN_TITLES = ["TitleA", "TitleBB", "TitleCCC", "MyTitle", "TitleEEEEE"]
RERUN_TEXTS = ["TextA", "TextBB", "TextCCC", "Message", "TextEEEEE"]


def vectors_for(name):
    v6 = "ipv6" in name
    vecs = base_vectors(v6)
    for x in vecs:
        x["tag"] = "T%dx" % x["port"]
    if name not in RERUN_MODULES:
        return vecs
    # rerun_fix.rb: CMD set from its own vector list on every target module.
    for i, x in enumerate(vecs):
        x["cmd"] = RERUN_CMDS[i]
    if name in RERUN_FIND_TAG:
        for i, x in enumerate(vecs):
            x["tag"] = RERUN_TAGS[i]
            x["cmd"] = "/bin/sh"
    if name in ("windows/download_exec", "windows/x64/download_exec"):
        for i, x in enumerate(vecs):
            x["url"] = RERUN_URLS[i]
    if name == "linux/x86/read_file":
        for i, x in enumerate(vecs):
            x["path"] = RERUN_PATHS[i]
    if name == "windows/dns_txt_query_exec":
        for i, x in enumerate(vecs):
            x["dns"] = RERUN_DNS[i]
    if name in ("windows/messagebox", "windows/x64/messagebox"):
        for i, x in enumerate(vecs):
            x["title"] = RERUN_TITLES[i]
            x["text"] = RERUN_TEXTS[i]
    if name in ("linux/x86/adduser", "linux/armle/adduser"):
        for i, x in enumerate(vecs):
            x["user"] = RERUN_USERS[i]
            x["pass"] = RERUN_PASSES[i]
    return vecs


# Modules whose generate() writes SHELL / ARGV0 at fixed offsets.
SHELL_OFFSETS = {
    "linux/armle/shell_reverse_tcp": (140, 156),
    "linux/armle/shell_bind_tcp": (176, 192),
    "linux/aarch64/shell_reverse_tcp": (136, None),
    "apple_ios/aarch64/shell_reverse_tcp": (136, None),
}


def rbytes(data):
    out = []
    for b in data:
        if 32 <= b < 127 and b not in (34, 92):
            out.append(chr(b))
        else:
            out.append("\\x%02x" % b)
    return 'b"' + "".join(out) + '"'


def rstr(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def field_enum(f):
    return "Field::" + f


def patch_rust(p):
    return (
        f"Patch{{field:Field::{p['field']},off:{p['off']},start:{p['start']},"
        f"len:{p['len']},rev:{'true' if p['rev'] else 'false'}}}"
    )


class Spec:
    """kind: offset|fixed|text|builtin. template bytes, patches, append."""

    def __init__(self, kind, template=b"", patches=(), append="None"):
        self.kind = kind
        self.template = template
        self.patches = list(patches)
        self.append = append


def resolve_ops(spec, opts):
    """Apply catalog patches exactly like the Rust engine; verify model."""
    fbytes = {}

    def host_bytes(need):
        h = opts["host"]
        ip = ipaddress.ip_address(h)
        if need == 6 and ip.version != 6:
            raise ValueError("need v6")
        if need == 4 and ip.version != 4:
            raise ValueError("need v4")
        return ip.packed

    def host_need(field):
        need = 4
        for p in spec.patches:
            if p["field"] == field:
                if p["len"] == 16 or p["start"] + p["len"] > 4:
                    need = 6
                elif p["start"] + p["len"] > need:
                    need = p["start"] + p["len"]
        return need

    for p in spec.patches:
        f = p["field"]
        if f == "LHost":
            fbytes[f] = host_bytes(host_need(f))
        elif f in ("RHost", "AHost"):
            fbytes[f] = host_bytes(host_need(f))
        elif f == "LPort":
            fbytes[f] = opts["port"].to_bytes(2, "big")
        elif f == "CPort":
            fbytes[f] = opts["port"].to_bytes(2, "big")
        elif f == "ExitNew":
            fbytes[f] = NEW_EXIT[opts["exitfunc"]].to_bytes(4, "little")
        elif f == "ExitXpfw":
            fbytes[f] = XPFW_EXIT[opts["exitfunc"]].to_bytes(4, "little")
        elif f == "Tag":
            fbytes[f] = opts["tag"].encode()
        elif f == "ScopeId":
            fbytes[f] = int(opts.get("scopeid", 7)).to_bytes(4, "little")
        elif f == "Shell":
            fbytes[f] = opts["shell"].encode().ljust(16, b"\0")
        elif f == "Argv0":
            fbytes[f] = opts["argv0"].encode().ljust(16, b"\0")
    buf = bytearray(spec.template)
    for p in spec.patches:
        src = fbytes[p["field"]]
        chunk = src[p["start"] : p["start"] + p["len"]]
        if len(chunk) != p["len"]:
            raise ValueError("short field " + p["field"])
        if p["rev"]:
            chunk = chunk[::-1]
        off = p["off"]
        if off + len(chunk) > len(buf):
            raise ValueError("patch out of range")
        buf[off : off + len(chunk)] = chunk
    if spec.append == "Cmd":
        buf += opts["cmd"].encode() + b"\0"
    elif spec.append == "Dll":
        buf += opts["dll"].encode() + b"\0"
    return bytes(buf)


def verify_binary(spec, rec):
    """Returns patched runs list if all 5 oracle runs are reproduced."""
    name = rec["name"]
    runs = [base64.b64decode(x) for x in rec["runs"]]
    vecs = vectors_for(name)
    out = []
    for i, v in enumerate(vecs):
        opts = dict(
            host=v["host"],
            port=v["port"],
            cmd=v["cmd"],
            exitfunc=v["exitfunc"],
            tag=v["tag"],
            shell=v["shell"],
            argv0=v.get("argv0", "sh"),
            scopeid=v.get("scopeid", 7),
            dll=v.get("dll", DLL),
        )
        try:
            got = resolve_ops(spec, opts)
        except Exception as e:
            return None, f"{e} (vector {i})"
        if got != runs[i]:
            return None, f"mismatch vector {i}: {len(got)} vs {len(runs[i])}"
        out.append(got)
    return out, None


def extract_fixed_patches(rec, vecs):
    """Derive byte-placement patch ops for fixed-length generated payloads."""
    name = rec["name"]
    runs = [base64.b64decode(x) for x in rec["runs"]]
    if len(set(len(x) for x in runs)) != 1 or len(runs[0]) == 0 or len(runs[0]) > 5000:
        return None, "variable length or too large"
    base = runs[0]
    diffset = set(
        i for k in range(1, 5) for i in range(len(base)) if runs[k][i] != base[i]
    )
    if not diffset:
        return None, "constant"
    opts = [o[0] for o in rec["options"]]

    def positions(pats):
        pos, start = [], 0
        while True:
            i = base.find(pats[0], start)
            if i < 0:
                break
            if all(
                runs[k][i : i + len(pats[0])] == pats[k] for k in range(1, 5)
            ) and any((i + b) in diffset for b in range(len(pats[0]))):
                pos.append(i)
            start = i + 1
        return pos

    fields = []

    def add_host(field, key):
        vals = [ipaddress.ip_address(v[key]).packed for v in vecs]
        if len(vals[0]) not in (4, 16):
            return
        fields.append((field, "host", vals))

    if "LHOST" in opts:
        add_host("LHost", "host")
    if "RHOST" in opts:
        add_host("RHost", "host")
    if "AHOST" in opts:
        add_host("AHost", "host")
    if "LPORT" in opts:
        fields.append(("LPort", "port", [v["port"].to_bytes(2, "big") for v in vecs]))
    if "CPORT" in opts:
        fields.append(("CPort", "port", [v["port"].to_bytes(2, "big") for v in vecs]))
    if "TAG" in opts:
        fields.append(("Tag", "tag", [v["tag"].encode() for v in vecs]))

    cands = {}
    for field, ftype, fvals in fields:
        nbytes = len(fvals[0])
        clist = []
        if ftype == "tag":
            pos = positions(fvals)
            if pos:
                clist.append(([(i, 0, nbytes, False) for i in pos],))
        else:
            for label, idx, rev in (
                ("be", tuple(range(nbytes)), False),
                ("le", tuple(range(nbytes - 1, -1, -1)), True),
            ):
                pats = [bytes(v[i] for i in idx) for v in fvals]
                pos = positions(pats)
                if pos:
                    revflag = label == "le" and nbytes > 1
                    # chunks for split pairs below use rev on start slice; contiguous LE = reverse whole field
                    clist.append(([(i, 0, nbytes, revflag) for i in pos],))
            if nbytes == 4:
                for label, a, b, rev in (
                    ("splitMSB", (0, 1), (2, 3), False),
                    ("splitLSB", (0, 1), (2, 3), True),
                ):
                    pa = [bytes(v[i] for i in a) for v in fvals]
                    pb = [bytes(v[i] for i in b) for v in fvals]
                    posa, posb = positions(pa), positions(pb)
                    if posa and posb:
                        placements = [(i, 0, 2, rev) for i in posa] + [
                            (i, 2, 2, rev) for i in posb
                        ]
                        clist.append((placements,))
        if clist:
            cands[field] = clist
    fnames = list(cands.keys())
    if not fnames:
        return None, "no patchable fields"
    for combo in itertools.product(*[cands[f] for f in fnames]):
        cover = set()
        for (placements,) in combo:
            for off, start, ln, rev in placements:
                cover.update(range(off, off + ln))
        if diffset <= cover:
            patches = []
            for (placements,), field in zip(combo, fnames):
                for off, start, ln, rev in placements:
                    patches.append(
                        dict(field=field, off=off, start=start, len=ln, rev=rev)
                    )
            return patches, None
    return None, "no byte-placement model covers the diff"


def text_spec(rec):
    """Derive a literal-substitution text template; returns Spec or reason."""
    name = rec["name"]
    runs = [base64.b64decode(x) for x in rec["runs"]]
    try:
        texts = [x.decode("utf-8") for x in runs]
    except UnicodeDecodeError:
        return None, "binary"
    if any("\x00" in x or "\x1f" in x for x in texts):
        return None, "binary"
    vecs = vectors_for(name)
    opts = [o[0] for o in rec["options"]]
    keymap = [
        ("LHOST", "host"),
        ("RHOST", "host"),
        ("AHOST", "host"),
        ("LPORT", "port"),
        ("CPORT", "port"),
        ("CMD", "cmd"),
        ("URL", "url"),
        ("PATH", "path"),
        ("TAG", "tag"),
        ("DNSZONE", "dns"),
        ("USER", "user"),
        ("PASS", "pass"),
        ("TITLE", "title"),
        ("TEXT", "text"),
        ("SHELL", "shell"),
        ("BashPath", "bashpath"),
        ("ShellPath", "shellpath"),
    ]
    if name not in RERUN_MODULES:
        if "BashPath" in opts:
            for x in vecs:
                x["bashpath"] = "bash"
        if "ShellPath" in opts:
            for x in vecs:
                x["shellpath"] = "sh"
    keys = []
    for opt, key in keymap:
        if opt in opts and key not in [k for _, k in keys] and key in vecs[0]:
            keys.append((opt, key))
    tpl = texts[0]
    optdefs = {o[0]: o[2] for o in rec["options"]}
    pairs = []
    for opt, key in keys:
        vals = [str(vecs[i][key]) for i in range(5)]
        v0 = vals[0]
        if len(set(vals)) <= 1:
            # Constant across oracle vectors. ORACLE_FIXED_OPTS may inject a
            # fixed value for a module option whose real default differs, so
            # keep a marker there and let the engine fall back to the real
            # module default.
            if opt != "ShellPath" or str(optdefs.get(opt) or "") == v0:
                continue
        if v0:
            pairs.append((len(v0), opt, key, v0))
    mapping = []  # (marker, opt)
    for _, opt, key, v0 in sorted(pairs, reverse=True):
        marker = f"{DS}{opt}{DS}"
        if v0 in tpl:
            tpl = tpl.replace(v0, marker)
            mapping.append((marker, opt))
    # verify against all vectors
    for i in range(1, 5):
        t = tpl
        for marker, opt in mapping:
            key = dict(keymap)[opt]
            t = t.replace(marker, str(vecs[i][key]))
        if t.encode() != runs[i]:
            return None, f"text substitute mismatch vector {i}"
    if not mapping:
        return None, "constant"
    return Spec("text", tpl.encode(), [], "None"), None


def reason_for(rec):
    n = rec["name"]
    if "meterpreter" in n:
        return "meterpreter: stage blob and TLV session protocol not ported"
    if "powershell" in n:
        return "PowerShell script builder not ported"
    if n.startswith(("generic/shell",)):
        return "platform-generic stubs not ported"
    if rec.get("error"):
        return "upstream generation failed in oracle: " + str(rec["error"])[:70]
    if any(n.startswith(p) for p in ("python/", "ruby/", "php/", "nodejs/", "r/")):
        return "generated script payload not ported"
    if n.startswith(("cmd/", "firefox/", "java/")):
        return "generated command/script payload not ported"
    if any(n.startswith(p) for p in ("bsd/sparc/", "solaris/sparc/")):
        return "generated SPARC shellcode not ported (oracle vectors invariant)"
    if "/exec" in n or "adduser" in n or "download" in n or "messagebox" in n:
        return "generated command payload not ported"
    return "generated per-arch shellcode not ported"


def main():
    oracle = Path(sys.argv[1])
    crate = Path(sys.argv[2])
    recs = json.loads(oracle.read_text(encoding="utf-8"))
    by_name = {r["name"]: r for r in recs}

    entries = []
    vectors_out = []
    support_counts = {
        "offset": 0,
        "fixed": 0,
        "text": 0,
        "builtin": 0,
        "unsupported": 0,
    }

    for rec in recs:
        name = rec["name"]
        display = rec.get("display_name") or name
        arch = ",".join(rec.get("arch") or [])
        platform = ",".join(rec.get("platform") or [])
        optmap = {o[0]: o for o in rec.get("options", [])}
        tag_default = str(optmap.get("TAG", [None, None, ""])[2] or "")
        try:
            cport_default = int(optmap.get("CPORT", [None, None, 0])[2] or 0)
        except (TypeError, ValueError):
            cport_default = 0
        try:
            scopeid_default = int(optmap.get("SCOPEID", [None, None, 0])[2] or 0)
        except (TypeError, ValueError):
            scopeid_default = 0
        cmd_default = str(optmap.get("CMD", [None, None, ""])[2] or "")
        if name == "linux/x86/shell_reverse_tcp":
            cmd_default = "/bin/sh"
        shellpath_default = str(optmap.get("ShellPath", [None, None, ""])[2] or "")

        kind = "unsupported"
        reason = ""
        spec = None
        runs = None
        vecs = None
        if "runs" in rec:
            vecs = vectors_for(name)
            try:
                runs = [base64.b64decode(x) for x in rec["runs"]]
            except Exception:
                runs = None

        # 1. Builtin generated payloads ported directly in Rust.
        if name == "linux/x86/shell_reverse_tcp":
            kind, spec = "builtin", Spec("builtin", b"", [], "None")
            runs, vecs = [base64.b64decode(x) for x in rec["runs"]], vectors_for(name)
        # 2. Offset templates from module_info.
        elif (
            runs is not None
            and rec.get("template_len", 0) > 0
            and "powershell" not in name
        ):
            tpl = base64.b64decode(rec["template_b64"])
            patches = []
            offsets = rec.get("offsets") or {}
            exit_field = (
                "ExitXpfw" if name == "windows/shell_bind_tcp_xpfw" else "ExitNew"
            )
            for key, (off, typ) in offsets.items():
                if key in ("LHOST", "RHOST", "AHOST"):
                    fld = {"LHOST": "LHost", "RHOST": "RHost", "AHOST": "AHost"}[key]
                    if typ == "ADDR":
                        patches.append(
                            dict(field=fld, off=off, start=0, len=4, rev=False)
                        )
                    elif typ == "ADDR6":
                        patches.append(
                            dict(field=fld, off=off, start=0, len=16, rev=False)
                        )
                    elif typ == "ADDR16MSB":
                        patches.append(
                            dict(field=fld, off=off[0], start=0, len=2, rev=False)
                        )
                        patches.append(
                            dict(field=fld, off=off[1], start=2, len=2, rev=False)
                        )
                    elif typ == "ADDR16LSB":
                        patches.append(
                            dict(field=fld, off=off[0], start=0, len=2, rev=True)
                        )
                        patches.append(
                            dict(field=fld, off=off[1], start=2, len=2, rev=True)
                        )
                    else:
                        raise ValueError("offset type " + typ)
                elif key == "LPORT":
                    patches.append(
                        dict(field="LPort", off=off, start=0, len=2, rev=False)
                    )
                elif key == "CPORT":
                    patches.append(
                        dict(field="CPort", off=off, start=0, len=2, rev=False)
                    )
                elif key == "EXITFUNC":
                    patches.append(
                        dict(field=exit_field, off=off, start=0, len=4, rev=False)
                    )
                elif key == "TAG":
                    tl = len(str(optmap.get("TAG", [None, None, ""])[2] or "TAGa"))
                    patches.append(
                        dict(field="Tag", off=off, start=0, len=4, rev=False)
                    )
                elif key == "SCOPEID":
                    patches.append(
                        dict(field="ScopeId", off=off, start=0, len=4, rev=False)
                    )
                else:
                    raise ValueError("offset key " + key)
            # SHELL / ARGV0: module generate() writes these at fixed slots.
            if "SHELL" in optmap or "ARGV0" in optmap:
                if name not in SHELL_OFFSETS:
                    raise ValueError(name + ": SHELL slot offset unknown")
                sh_off, ar_off = SHELL_OFFSETS[name]
                if "SHELL" in optmap:
                    patches.append(
                        dict(field="Shell", off=sh_off, start=0, len=16, rev=False)
                    )
                if "ARGV0" in optmap:
                    patches.append(
                        dict(
                            field="Argv0",
                            off=ar_off,
                            start=0,
                            len=len(tpl) - ar_off,
                            rev=False,
                        )
                    )
            append = "None"
            if name in ("windows/exec", "windows/x64/exec"):
                append = "Cmd"
            elif name in ("windows/loadlibrary", "windows/x64/loadlibrary"):
                append = "Dll"
            spec = Spec("offset", tpl, patches, append)
            got, err = verify_binary(spec, rec)
            if err:
                # downgrade with diagnostic
                print(f"WARN offset {name}: {err}")
                spec = None
            else:
                kind = "offset"
        # 3. Generated fixed-length binary payloads (host/port byte placements).
        if spec is None and runs is not None and rec.get("template_len", 0) <= 0:
            diff_patches, err = extract_fixed_patches(rec, vecs)
            if diff_patches is not None:
                if name == "linux/x64/shell_reverse_ipv6_tcp":
                    # sockaddr_in6 sin6_scope_id (4-byte LE) at offset 86; constant 7
                    # across the oracle runs, so diff extraction cannot see it.
                    diff_patches.append(
                        dict(field="ScopeId", off=86, start=0, len=4, rev=False)
                    )
                spec = Spec("fixed", runs[0], diff_patches, "None")
                got, verr = verify_binary(spec, rec)
                if verr:
                    print(f"WARN fixed {name}: {verr}")
                    spec = None
                else:
                    kind = "fixed"
        # 4. Text literal-substitution templates.
        if spec is None and runs is not None and rec.get("template_len", 0) <= 0:
            spec2, err = text_spec(rec)
            if spec2 is not None:
                spec = spec2
                kind = "text"
        # 5. Constant payloads (no option-driven output) become fixed templates.
        if spec is None and runs is not None and rec.get("template_len", 0) <= 0:
            if len(set(runs)) == 1 and 0 < len(runs[0]) <= 5000:
                affecting = [
                    (o[0], o[2], o[3])
                    for o in rec["options"]
                    if o[0] in OUTPUT_OPTS and (o[3] or o[2] not in (None, ""))
                ]
                if not affecting:
                    spec = Spec("fixed", runs[0], [], "None")
                    kind = "fixed"
        if spec is None:
            kind = "unsupported"
            if not reason:
                reason = reason_for(rec)

        # Default output format / ELF/EXE wrapping eligibility.
        is_bin = kind in ("offset", "fixed", "builtin")
        elf_tpl = "None"
        default_fmt = "raw"
        if (
            is_bin
            and platform.startswith("Msf::Module::Platform::Linux")
            or (is_bin and name.startswith("linux/"))
            or (is_bin and "linux" in platform.lower())
        ):
            if "x64" in arch or "x86_64" in arch:
                elf_tpl, default_fmt = "X64", "elf"
            elif arch == "x86":
                elf_tpl, default_fmt = "X86", "elf"
        if is_bin and (
            name.startswith("windows/x64/")
            or ("windows" in platform.lower() and ("x64" in arch or "x86_64" in arch))
        ):
            if default_fmt == "raw":
                default_fmt = "exe"
        if kind == "unsupported":
            default_fmt = "raw"

        if kind != "unsupported":
            support_counts[kind] += 1
            # Build the oracle test vector list for this payload: mirror the
            # options the oracle passed (only those the module actually reads).
            fields = {p["field"] for p in spec.patches}
            markers = (
                set(re.findall(rb"\x1f([A-Za-z]+)\x1f", spec.template))
                if kind == "text"
                else set()
            )
            markers = {m.decode() for m in markers}
            uses_cmd = spec.append == "Cmd" or kind == "builtin" or "CMD" in markers
            vlist = []
            for v in vecs:
                o = {"lhost": v["host"], "lport": v["port"]}
                if "RHost" in fields or "RHOST" in markers:
                    o["rhost"] = v["host"]
                if "AHost" in fields or "AHOST" in markers:
                    o["ahost"] = v["host"]
                if "CPort" in fields or "CPORT" in markers:
                    o["cport"] = v["port"]
                if uses_cmd:
                    o["cmd"] = v["cmd"]
                if fields & {"ExitNew", "ExitXpfw"}:
                    o["exitfunc"] = v["exitfunc"]
                if "Tag" in fields or "TAG" in markers:
                    o["tag"] = v["tag"]
                if "Shell" in fields or "SHELL" in markers:
                    o["shell"] = v["shell"]
                if "Argv0" in fields:
                    o["argv0"] = v["argv0"]
                if "ScopeId" in fields:
                    o["scopeid"] = 7
                if "ShellPath" in markers or "SHELLPATH" in markers:
                    o["shellpath"] = "sh"
                if spec.append == "Dll":
                    o["dll"] = DLL
                vlist.append(o)
            vectors_out.append(
                {
                    "name": name,
                    "kind": kind,
                    "options": vlist,
                    "expected": [base64.b64encode(x).decode() for x in runs],
                }
            )
        else:
            support_counts["unsupported"] += 1

        entries.append(
            dict(
                name=name,
                display=display,
                arch=arch,
                platform=platform,
                kind=kind,
                template=spec.template if spec else b"",
                patches=spec.patches if spec else [],
                append=spec.append if spec else "None",
                reason=reason if kind == "unsupported" else "",
                default_fmt=default_fmt,
                elf_tpl=elf_tpl,
                tag_default=tag_default,
                cport_default=cport_default,
                scopeid_default=scopeid_default,
                cmd_default=cmd_default,
                shellpath_default=shellpath_default,
            )
        )

    # ---------------- emit catalog.rs ----------------
    out = []
    out.append("// @generated by tools/gen_catalog.py from the Metasploit 6.5.9 oracle")
    out.append(
        "// (modules/payloads/singles/*). Do not edit by hand; re-run the generator."
    )
    out.append("#![allow(dead_code)]")
    out.append("")
    out.append("""#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind { Offset, Fixed, Text, Builtin, Unsupported }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field { LHost, RHost, AHost, LPort, CPort, ExitNew, ExitXpfw, Tag, ScopeId, Shell, Argv0 }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Append { None, Cmd, Dll }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ElfTpl { None, X64, X86 }

#[derive(Clone, Copy)]
pub(crate) struct Patch {
    pub field: Field,
    pub off: u32,
    pub start: u8,
    pub len: u8,
    pub rev: bool,
}

pub(crate) struct Entry {
    pub name: &'static str,
    pub display: &'static str,
    pub arch: &'static str,
    pub platform: &'static str,
    pub kind: Kind,
    pub template: &'static [u8],
    pub patches: &'static [Patch],
    pub append: Append,
    pub reason: &'static str,
    pub default_fmt: &'static str,
    pub elf_tpl: ElfTpl,
    pub tag_default: &'static str,
    pub cport_default: u16,
    pub scopeid_default: u32,
    pub cmd_default: &'static str,
    pub shellpath_default: &'static str,
}
""")
    for i, e in enumerate(entries):
        patches = "&[" + ",".join(patch_rust(p) for p in e["patches"]) + "]"
        out.append(
            "pub(crate) static E_%d: Entry = Entry{name:%s,display:%s,arch:%s,platform:%s,kind:Kind::%s,"
            "template:%s,patches:%s,append:Append::%s,reason:%s,default_fmt:%s,elf_tpl:ElfTpl::%s,"
            "tag_default:%s,cport_default:%d,scopeid_default:%d,cmd_default:%s,shellpath_default:%s};"
            % (
                i,
                rstr(e["name"]),
                rstr(e["display"]),
                rstr(e["arch"]),
                rstr(e["platform"]),
                {
                    "offset": "Offset",
                    "fixed": "Fixed",
                    "text": "Text",
                    "builtin": "Builtin",
                    "unsupported": "Unsupported",
                }[e["kind"]],
                rbytes(e["template"]),
                patches,
                e["append"],
                rstr(e["reason"]),
                rstr(e["default_fmt"]),
                e["elf_tpl"],
                rstr(e["tag_default"]),
                e["cport_default"],
                e["scopeid_default"],
                rstr(e["cmd_default"]),
                rstr(e["shellpath_default"]),
            )
        )
    out.append(
        "pub(crate) static ENTRIES: &[&Entry] = &["
        + ",".join(f"&E_{i}" for i in range(len(entries)))
        + "];"
    )
    (crate / "src" / "catalog.rs").write_text("\n".join(out) + "\n", encoding="utf-8")

    # ---------------- emit tests/vectors.json ----------------
    (crate / "tests").mkdir(exist_ok=True)
    (crate / "tests" / "vectors.json").write_text(
        json.dumps(vectors_out), encoding="utf-8"
    )

    print("entries", len(entries), support_counts)
    by_kind = {}
    for e in entries:
        by_kind.setdefault(e["kind"], []).append(e["name"])
    for k in ("offset", "text", "fixed", "builtin"):
        print(f"--- {k} ({len(by_kind.get(k, []))})")
        print("\n".join("  " + n for n in by_kind.get(k, [])))


if __name__ == "__main__":
    main()
