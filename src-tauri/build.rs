// The Tauri build helpers, and for BASIR Station HIL (Cargo feature `field`) its own app identity.
//
// The edition's identity. `tauri.field.conf.json` is merged over `tauri.conf.json` here and for the crate's
//    `generate_context!` (TAURI_CONFIG), so the feature alone gives the program its own product name, bundle
//    identifier (its own data folder), window without devtools and capability, however it is built.
fn main() {
    if std::env::var_os("CARGO_FEATURE_FIELD").is_some() {
        field_identity();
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
