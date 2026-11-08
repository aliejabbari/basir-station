// The Tauri build helpers, and for BASIR Station HIL (Cargo feature `field`) two more things:
//
// 1. The edition's identity. `tauri.field.conf.json` is merged over `tauri.conf.json` here and for the crate's
//    `generate_context!` (TAURI_CONFIG), so the feature alone gives the program its own product name, bundle
//    identifier (its own data folder), window without devtools and capability, however it is built.
// 2. The candidate passwords, read now and put into the program masked (not encrypted): from the environment
//    variable BASIR_FIELD_PASSWORDS (one per line), else from `src-tauri/field_secrets.local` (git ignores it).
//    A release build without them fails; a debug or test build gets the loopback tests' dummy passwords.
//    They are never printed, and never written in the clear under target/: cargo would keep the value of a
//    `rerun-if-env-changed` variable in its fingerprint files, so the script runs on every build instead.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::path::Path;

const DUMMY: [&str; 2] = ["basir-field-dummy-1", "basir-field-dummy-2"];
const MAX: usize = 8;

fn main() {
    if std::env::var_os("CARGO_FEATURE_FIELD").is_some() {
        field_identity();
        field_secrets();
    }
    tauri_build::build()
}

/// RFC 7396 merge patch, as Tauri merges its config files.
fn merge(base: &mut serde_json::Value, patch: &serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(b), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                if v.is_null() {
                    b.remove(k);
                } else {
                    merge(b.entry(k.clone()).or_insert(serde_json::Value::Null), v);
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

fn field_identity() {
    println!("cargo:rerun-if-changed=tauri.field.conf.json");
    let overlay: serde_json::Value = serde_json::from_str(&std::fs::read_to_string("tauri.field.conf.json").expect("src-tauri/tauri.field.conf.json")).expect("tauri.field.conf.json is JSON");
    let given = std::env::var("TAURI_CONFIG").ok().filter(|s| !s.trim().is_empty());
    let mut cfg: serde_json::Value = given.as_deref().map(|s| serde_json::from_str(s).expect("TAURI_CONFIG is JSON")).unwrap_or_else(|| serde_json::json!({}));
    // the Tauri CLI (it sets TAURI_CLI_VERBOSITY) bundles with the config it was given: a field build bundled
    // without the field config would install over the full BASIR Station
    if std::env::var_os("TAURI_CLI_VERBOSITY").is_some() && cfg.get("identifier") != overlay.get("identifier") {
        eprintln!("\nBASIR Station HIL is built with its own config, or its installer would replace the full BASIR Station:\n    npx tauri build --config src-tauri/tauri.field.conf.json\n");
        std::process::exit(1);
    }
    merge(&mut cfg, &overlay);
    let text = serde_json::to_string(&cfg).expect("JSON");
    // SAFETY: a build script is one thread; tauri-build below reads it
    unsafe { std::env::set_var("TAURI_CONFIG", &text) };
    println!("cargo:rustc-env=TAURI_CONFIG={text}");
}

/// One password per line; blank lines and `#` comments skipped, spaces at either end of a line ignored.
fn parse(text: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for l in text.lines().map(str::trim) {
        if !l.is_empty() && !l.starts_with('#') && !v.iter().any(|x| x == l) {
            v.push(l.to_string());
        }
    }
    v
}

fn field_secrets() {
    // see the top: run on every build, never `rerun-if-env-changed` (cargo would store the value)
    println!("cargo:rerun-if-changed=.field-secrets-are-read-on-every-build");
    println!("cargo:rerun-if-changed=field_secrets.local");
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let (from, mut list) = match std::env::var("BASIR_FIELD_PASSWORDS") {
        Ok(v) if !parse(&v).is_empty() => ("BASIR_FIELD_PASSWORDS", parse(&v)),
        _ => match std::fs::read_to_string(Path::new("field_secrets.local")) {
            Ok(t) if !parse(&t).is_empty() => ("src-tauri/field_secrets.local", parse(&t)),
            _ => ("", vec![]),
        },
    };
    let dummy = list.is_empty();
    if dummy {
        if release {
            eprintln!(
                "\nBASIR Station HIL: no candidate passwords for the boards, so this release build stops.\n\
                 Give them, one per line, in the environment variable BASIR_FIELD_PASSWORDS, or in the file\n\
                 src-tauri/field_secrets.local (git ignores it). In GitHub Actions: the repository secret\n\
                 BASIR_FIELD_PASSWORDS. See README, \"BASIR Station HIL\".\n"
            );
            std::process::exit(1);
        }
        println!("cargo:warning=BASIR Station HIL: no candidate passwords given; this debug build carries the test dummies and opens no real board");
        list = DUMMY.iter().map(|s| s.to_string()).collect();
    } else if list.len() > MAX {
        eprintln!("\nBASIR Station HIL: {} lines in {from}; at most {MAX} candidate passwords (one per line)\n", list.len());
        std::process::exit(1);
    } else {
        println!("cargo:warning=BASIR Station HIL: {} candidate password(s) from {from}", list.len());
    }
    // masked with random bytes of this build (one mask per password): no password stands in the program as text
    let rs = RandomState::new();
    let mut n: u64 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
    let mut byte = move || {
        n = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
        (rs.hash_one(n) >> 24) as u8
    };
    let mut out = String::from("// Made by build.rs for this build: the candidate passwords, each masked with its own random bytes.\n");
    out.push_str(&format!("pub const DUMMY: bool = {dummy};\n"));
    out.push_str("pub const BLOB: &[(&[u8], &[u8])] = &[\n");
    for p in &list {
        let mask: Vec<u8> = (0..p.len()).map(|_| byte()).collect();
        let data: Vec<u8> = p.bytes().zip(mask.iter()).map(|(c, m)| c ^ m).collect();
        out.push_str(&format!("    (&{mask:?}, &{data:?}),\n"));
    }
    out.push_str("];\n");
    let dst = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("field_secrets.rs");
    std::fs::write(dst, out).expect("write field_secrets.rs");
}
