//! BASIR `.cfg` files, read exactly as `src/config.cpp` reads them, compared with each
//! other and with the keys a build's binary actually reads, and edited in place.
//!
//! The parser rules are BASIR's, not INI's: lines are trimmed, a line starting with `#`
//! or `;` is skipped, `[name]` opens a section, `key = value` splits at the first `=`,
//! an inline comment is cut at the first `#` or `;` anywhere in the value, and the last
//! assignment of a key wins. A top-level `include` is merged under the including file.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::Binary;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    pub section: String,
    pub key: String,
    pub value: String,
    /// 1-based line number in the text.
    pub line: usize,
}

impl Entry {
    pub fn full_key(&self) -> String {
        if self.section.is_empty() {
            self.key.clone()
        } else {
            format!("{}.{}", self.section, self.key)
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Duplicate {
    pub key: String,
    pub lines: Vec<usize>,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Parsed {
    /// The effective value of every key (`section.key`), last assignment wins.
    pub kv: BTreeMap<String, String>,
    /// Every assignment in file order.
    pub entries: Vec<Entry>,
    pub sections: Vec<String>,
    pub duplicates: Vec<Duplicate>,
}

fn cut_inline_comment(val: &str) -> &str {
    let mut v = val;
    for ch in ['#', ';'] {
        if let Some(pos) = v.find(ch) {
            v = v[..pos].trim();
        }
    }
    v
}

pub fn parse(text: &str) -> Parsed {
    let mut p = Parsed::default();
    let mut section = String::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            section = line[1..line.len() - 1].trim().to_string();
            if !p.sections.contains(&section) {
                p.sections.push(section.clone());
            }
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim().to_string();
        let value = cut_inline_comment(line[eq + 1..].trim()).to_string();
        let e = Entry { section: section.clone(), key, value, line: i + 1 };
        p.kv.insert(e.full_key(), e.value.clone());
        p.entries.push(e);
    }
    let mut seen: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, e) in p.entries.iter().enumerate() {
        seen.entry(e.full_key()).or_default().push(idx);
    }
    for (key, idxs) in seen {
        if idxs.len() > 1 {
            p.duplicates.push(Duplicate {
                key,
                lines: idxs.iter().map(|&i| p.entries[i].line).collect(),
                values: idxs.iter().map(|&i| p.entries[i].value.clone()).collect(),
            });
        }
    }
    p
}

/// `true`, `1`, `yes`, `on` (any case), as BASIR's get_bool reads them.
pub fn truthy(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

/// A section's `enabled` flag; a section without one counts as on.
pub fn section_enabled(kv: &BTreeMap<String, String>, section: &str) -> bool {
    kv.get(&format!("{section}.enabled")).map(|v| truthy(v)).unwrap_or(true)
}

// ─────────────────────────────── diff ───────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct Diff {
    pub changed: Vec<(String, String, String)>,
    pub added: Vec<(String, String)>,
    pub removed: Vec<(String, String)>,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }
}

/// What changes from `a` to `b`, key by key (values compared after BASIR's trimming).
pub fn diff(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> Diff {
    let mut d = Diff::default();
    for (k, va) in a {
        match b.get(k) {
            Some(vb) if vb != va => d.changed.push((k.clone(), va.clone(), vb.clone())),
            Some(_) => {}
            None => d.removed.push((k.clone(), va.clone())),
        }
    }
    for (k, vb) in b {
        if !a.contains_key(k) {
            d.added.push((k.clone(), vb.clone()));
        }
    }
    d
}

// ─────────────────────── config against a build ───────────────────────

/// Keys every BASIR build reads under `matcher.N`, whose short literals the linker may
/// have merged into longer strings (so they cannot be found in the binary on their own).
const MATCHER_CORE: &[&str] = &["name", "type", "enabled"];

#[derive(Debug, Clone, Default, Serialize)]
pub struct Compatibility {
    /// Keys the binary does not read: BASIR ignores them silently.
    pub unknown_keys: Vec<String>,
    /// Whole sections the binary knows nothing about.
    pub unknown_sections: Vec<String>,
    /// Keys the binary reads that the config leaves at their built-in default.
    pub defaulted_keys: Vec<String>,
}

/// Which keys of a config a build would ignore. Needs a scanned binary (deep probe).
pub fn compatibility(kv: &BTreeMap<String, String>, bin: &Binary) -> Compatibility {
    let keys: BTreeSet<&str> = bin.cfg_keys.iter().map(|s| s.as_str()).collect();
    let prefixes: Vec<&str> = bin.cfg_keys.iter().filter(|k| k.ends_with('_')).map(|s| s.as_str()).collect();
    let matcher_keys: BTreeSet<&str> = bin.matcher_keys.iter().map(|s| s.as_str()).collect();
    let known_sections: BTreeSet<&str> =
        bin.cfg_keys.iter().filter_map(|k| k.split('.').next()).collect();

    let mut c = Compatibility::default();
    let mut sections_seen = BTreeSet::new();
    for k in kv.keys() {
        if k == "include" {
            continue;
        }
        let section = k.rsplit_once('.').map(|(s, _)| s).unwrap_or("");
        let top = section.split('.').next().unwrap_or("");
        sections_seen.insert(top.to_string());
        if top == "matcher" {
            let leaf = k.rsplit('.').next().unwrap_or("");
            if MATCHER_CORE.contains(&leaf) || matcher_keys.contains(leaf) {
                continue;
            }
            c.unknown_keys.push(k.clone());
            continue;
        }
        if keys.contains(k.as_str()) {
            continue;
        }
        let by_prefix = prefixes.iter().any(|p| {
            k.strip_prefix(p).map(|rest| !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit())).unwrap_or(false)
        });
        if by_prefix {
            continue;
        }
        c.unknown_keys.push(k.clone());
    }
    for s in sections_seen {
        if !s.is_empty() && s != "matcher" && !known_sections.contains(s.as_str()) {
            c.unknown_sections.push(s);
        }
    }
    for k in &bin.cfg_keys {
        if !k.ends_with('_') && !kv.contains_key(k) {
            c.defaulted_keys.push(k.clone());
        }
    }
    c
}

// ─────────────────────────────── editing ───────────────────────────────

/// Set `section.key = value` in a config's text and keep everything else as it is:
/// comments, order, alignment and the inline comment of the edited line. The effective
/// (last) assignment is the one changed; a missing key is added at the end of its
/// section, and a missing section at the end of the file.
pub fn set_value(text: &str, section: &str, key: &str, value: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut cur = String::new();
    let mut hit: Option<usize> = None;
    let mut section_last_line: Option<usize> = None;
    let mut section_header: Option<usize> = None;
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            cur = line[1..line.len() - 1].trim().to_string();
            if cur == section {
                section_header = Some(i);
                section_last_line = Some(i);
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(eq) = line.find('=') {
            if cur == section {
                section_last_line = Some(i);
                if line[..eq].trim() == key {
                    hit = Some(i);
                }
            }
        }
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    if let Some(i) = hit {
        let raw = lines[i];
        let ending = if raw.ends_with("\r\n") { "\r\n" } else if raw.ends_with('\n') { "\n" } else { "" };
        let body = raw.trim_end_matches(['\r', '\n']);
        let eq = body.find('=').unwrap_or(body.len());
        let after = &body[eq + 1..];
        let lead_ws = &after[..after.len() - after.trim_start().len()];
        let rest = after.trim_start();
        let comment_at = rest.find(['#', ';']);
        let tail = match comment_at {
            Some(pos) => {
                let before_comment = &rest[..pos];
                let gap = &before_comment[before_comment.trim_end().len()..];
                format!("{}{}", if gap.is_empty() { " " } else { gap }, &rest[pos..])
            }
            None => String::new(),
        };
        out[i] = format!("{}={}{}{}{}", &body[..eq], if lead_ws.is_empty() { " " } else { lead_ws }, value, tail, ending);
    } else if let Some(last) = section_last_line {
        let width = key.len().max(17);
        let line = format!("{key:<width$} = {value}{nl}");
        if !out[last].ends_with('\n') {
            out[last].push_str(nl);
        }
        out.insert(last + 1, line);
        let _ = section_header;
    } else {
        let mut s = out.concat();
        if !s.is_empty() && !s.ends_with('\n') {
            s.push_str(nl);
        }
        s.push_str(&format!("{nl}[{section}]{nl}{key:<17} = {value}{nl}"));
        return s;
    }
    out.concat()
}

/// A short, human label for a config: its calibration label, else its file name without `.cfg`.
pub fn display_name(name: &str, label: Option<&str>) -> String {
    match label {
        Some(l) if !l.is_empty() => l.to_string(),
        _ => name.trim_end_matches(".cfg").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# head\ninclude = base.cfg\n[map]\nlens_cx           = 713.6   # Kashan pp\n\
lens_cy = 589.8\nlens_cx = 1 ; second\n\n[matcher.4]\ntype = loma_trt\nenabled = true\n[masih]\nband_1 = 50\n";

    #[test]
    fn parses_like_basir() {
        let p = parse(SAMPLE);
        assert_eq!(p.kv["map.lens_cx"], "1");
        assert_eq!(p.kv["map.lens_cy"], "589.8");
        assert_eq!(p.kv["include"], "base.cfg");
        assert_eq!(p.kv["matcher.4.type"], "loma_trt");
        assert_eq!(p.sections, vec!["map", "matcher.4", "masih"]);
        assert_eq!(p.duplicates.len(), 1);
        assert_eq!(p.duplicates[0].key, "map.lens_cx");
        assert_eq!(p.duplicates[0].lines, vec![4, 6]);
        assert_eq!(p.duplicates[0].values, vec!["713.6", "1"]);
    }

    #[test]
    fn inline_comment_cut_anywhere() {
        let p = parse("[a]\nx = a;b # c\ny = path/with#hash\n");
        assert_eq!(p.kv["a.x"], "a");
        assert_eq!(p.kv["a.y"], "path/with");
    }

    #[test]
    fn diff_reports_changes() {
        let a = parse("[a]\nx=1\ny=2\n").kv;
        let b = parse("[a]\nx=1\ny=3\nz=4\n").kv;
        let d = diff(&a, &b);
        assert_eq!(d.changed, vec![("a.y".into(), "2".into(), "3".into())]);
        assert_eq!(d.added, vec![("a.z".into(), "4".into())]);
        assert!(d.removed.is_empty());
    }

    #[test]
    fn compatibility_against_binary() {
        let bin = Binary {
            cfg_keys: vec!["map.lens_cx".into(), "map.lens_cy".into(), "masih.band_".into(), "masih.enabled".into()],
            matcher_keys: vec!["loma_engine_path".into()],
            ..Default::default()
        };
        let kv = parse("[map]\nlens_cx=1\nlens_cy=2\nlens_cz=3\n[masih]\nband_1=5\nband_x=6\n[matcher.4]\ntype=loma_trt\n\
loma_engine_path=/a\nlg_device=cuda\n[classical]\nmode=fallback\n").kv;
        let c = compatibility(&kv, &bin);
        assert_eq!(c.unknown_keys, vec!["classical.mode", "map.lens_cz", "masih.band_x", "matcher.4.lg_device"]);
        assert_eq!(c.unknown_sections, vec!["classical"]);
        assert_eq!(c.defaulted_keys, vec!["masih.enabled"]);
    }

    #[test]
    fn set_value_keeps_layout() {
        let out = set_value(SAMPLE, "map", "lens_cx", "745.47");
        assert!(out.contains("lens_cx           = 713.6   # Kashan pp\n"), "{out}");
        assert!(out.contains("lens_cx = 745.47 ; second\n"), "{out}");
        assert_eq!(parse(&out).kv["map.lens_cx"], "745.47");
        let out = set_value(SAMPLE, "map", "lens_fov_x", "74.9");
        assert_eq!(parse(&out).kv["map.lens_fov_x"], "74.9");
        assert!(out.find("lens_fov_x").unwrap() < out.find("[matcher.4]").unwrap());
        let out = set_value(SAMPLE, "agl", "enabled", "false");
        assert!(out.ends_with("\n[agl]\nenabled           = false\n"), "{out}");
        assert_eq!(parse(&out).kv.len(), parse(SAMPLE).kv.len() + 1);
    }

    #[test]
    fn set_value_adds_keys_and_sections_in_place() {
        let t = "# head\n[map]\ntiles_root = /a   # tiles\n\n# the classical stage follows\n[masih]\nenabled = true\n# end\n";
        // a missing key: after the last key of its section, before the comments that lead the next one
        let out = set_value(t, "map", "dem_path", "/d.tif");
        assert_eq!(out, "# head\n[map]\ntiles_root = /a   # tiles\ndem_path          = /d.tif\n\n# the classical stage follows\n[masih]\nenabled = true\n# end\n");
        // a missing section, then a second key into it
        let out = set_value(&out, "classical", "enabled", "true");
        let out = set_value(&out, "classical", "filter", "true");
        assert!(out.ends_with("# end\n\n[classical]\nenabled           = true\nfilter            = true\n"), "{out}");
        let p = parse(&out);
        assert_eq!(p.sections, vec!["map", "masih", "classical"]);
        assert_eq!((p.kv["classical.filter"].as_str(), p.kv["masih.enabled"].as_str()), ("true", "true"));
        // a matcher section's key; a file without a final newline
        let out = set_value("[matcher.4]\nname = loma", "matcher.4", "enabled", "false");
        assert_eq!(out, "[matcher.4]\nname = loma\nenabled           = false\n");
        // an empty section header gets its first key right under it
        let out = set_value("[poori]\n\n[x]\na = 1\n", "poori", "enabled", "true");
        assert_eq!(out, "[poori]\nenabled           = true\n\n[x]\na = 1\n");
    }

    #[test]
    fn set_value_preserves_crlf() {
        let t = "[a]\r\nx = 1\r\n";
        assert_eq!(set_value(t, "a", "x", "2"), "[a]\r\nx = 2\r\n");
    }
}
