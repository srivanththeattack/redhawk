//! Byte-for-byte comparison of every supported catalog payload against the
//! 5-vector Metasploit 6.5.9 oracle in `tests/vectors.json`.
//! Regenerate both with `tools/gen_catalog.py`.

use base64::Engine as _;
use redhawk_msf::{shellcode_with, Options};
use serde_json::Value;

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(str::to_string)
}

#[test]
fn matches_metasploit_oracle_vectors() {
    let data: Value = serde_json::from_str(include_str!("vectors.json")).unwrap();
    let recs = data.as_array().unwrap();
    let mut checked = 0usize;
    for rec in recs {
        let name = rec["name"].as_str().unwrap();
        let opts_list = rec["options"].as_array().unwrap();
        let expected = rec["expected"].as_array().unwrap();
        assert_eq!(opts_list.len(), expected.len(), "{name}");
        for (o, e) in opts_list.iter().zip(expected) {
            let opts = Options {
                lhost: s(o, "lhost").unwrap_or_default(),
                lport: o["lport"].as_u64().unwrap_or(0) as u16,
                rhost: s(o, "rhost"),
                ahost: s(o, "ahost"),
                cport: o.get("cport").and_then(|x| x.as_u64()).map(|x| x as u16),
                cmd: s(o, "cmd"),
                exitfunc: s(o, "exitfunc"),
                tag: s(o, "tag"),
                shell: s(o, "shell"),
                argv0: s(o, "argv0"),
                dll: s(o, "dll"),
                scopeid: o.get("scopeid").and_then(|x| x.as_u64()).map(|x| x as u32),
                shellpath: s(o, "shellpath"),
                encoder: None,
            };
            let want = base64::engine::general_purpose::STANDARD
                .decode(e.as_str().unwrap())
                .unwrap();
            let got = shellcode_with(name, &opts).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert_eq!(got, want, "{name}");
            checked += 1;
        }
    }
    assert!(checked >= 500, "only {checked} vectors checked");
}
