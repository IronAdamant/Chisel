//! Callers of changed functions, a few calls deep, for transitive test impact.
//!
//! Test edges link a test to the functions it calls itself. A change to `yaw_toward` reaches a
//! test that only calls `aligned`, which calls `yaw_toward`. `callers` walks that call graph
//! backwards from the changed functions, read from the source at query time (the snapshot
//! stores no code-to-code calls). Rust, C and C++ callers anywhere in the crates that can reach
//! the changed file are matched through the same call-site narrowing as test edges; in other
//! languages only callers in the changed file are followed.

use super::analyze::{declared_types, narrow_by_call_site, type_files};
use super::resolve::{type_idents, Ctx, RustResolver, TYPE_MENTIONED};
use super::*;
use crate::extract::calls::{call_sites, call_sites_scoped, use_paths, CallSite};
use crate::extract::rust_items::local_types;

/// A function that calls a changed function, `hops` calls away (1: calls it directly).
pub(super) struct Caller {
    pub id: String,
    pub name: String,
    /// The changed function this caller reaches.
    pub reaches: String,
    /// The file of the changed function it reaches.
    pub reaches_file: String,
    /// The caller's own type (its impl block), empty when it has none.
    pub owner: String,
    /// The function it calls on the way (the changed one at hop 1).
    pub via: String,
    pub hops: usize,
}

/// A function with more callers than this is a utility: walking past it reaches most tests and
/// says little about this change.
/// `file` as a key that lives as long as the snapshot rows (the text cache is keyed by those).
fn file_key<'a>(funcs: &BTreeMap<&'a str, Vec<Unit<'a>>>, file: &str) -> &'a str {
    funcs.get_key_value(file).map(|(k, _)| *k).unwrap_or("")
}

pub(super) const MAX_CALLERS_PER_FUNCTION: usize = 40;

/// A function on the walk: (file, name, its ids, the changed function it leads to, the owner
/// types of the definitions meant, `None` for any).
/// The last field is the changed function's file.
type Hop = (
    String,
    String,
    Vec<String>,
    String,
    Option<BTreeSet<String>>,
    String,
);

struct Unit<'a> {
    id: &'a str,
    name: &'a str,
    start: usize,
    end: usize,
}

/// Where a Rust function can be called from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Reach {
    /// Private: its module (the file, and child modules under the file's directory).
    Module,
    /// `pub(crate)`, `pub(super)`, `pub(in ..)`: its crate.
    Crate,
    Anywhere,
}

/// The reach of the function defined at 1-based `line`: its own `pub`, or anywhere when it is a
/// method of a trait impl or a trait (callable wherever the trait is).
pub(super) fn rust_reach(text: &str, line: usize) -> Reach {
    let lines: Vec<&str> = text.lines().collect();
    let Some(def) = lines.get(line.saturating_sub(1)) else {
        return Reach::Anywhere;
    };
    let mut sig = def.trim_start();
    while sig.starts_with("#[") {
        sig = sig
            .find(']')
            .map(|e| sig[e + 1..].trim_start())
            .unwrap_or("");
    }
    let indent = def.len() - def.trim_start().len();
    if indent > 0 {
        // The enclosing item: the nearest line above with less indentation.
        for above in lines[..line.saturating_sub(1)].iter().rev() {
            let t = above.trim_start();
            if t.is_empty()
                || above.len() - t.len() >= indent
                || t.starts_with("//")
                || t.starts_with('#')
                || t.starts_with('}')
            {
                continue;
            }
            let item = t.trim_start_matches("pub ").trim_start_matches("unsafe ");
            if item.starts_with("trait ")
                || (item.starts_with("impl") && item.split_whitespace().any(|w| w == "for"))
            {
                return Reach::Anywhere;
            }
            break;
        }
    }
    if sig.starts_with("pub(") {
        Reach::Crate
    } else if sig.starts_with("pub ") {
        Reach::Anywhere
    } else {
        Reach::Module
    }
}

/// Files a private item in `file` is visible from: the file and its child modules.
pub(super) fn in_module(file: &str, other: &str) -> bool {
    if file == other {
        return true;
    }
    let dir = match file.rsplit_once('/') {
        Some((d, "lib.rs" | "main.rs" | "mod.rs")) => d.to_string(),
        _ => file.trim_end_matches(".rs").to_string(),
    };
    other.starts_with(&format!("{dir}/"))
}

impl Engine {
    /// Callers of `seeds` (`(file, function name)`), up to `depth - 1` calls away.
    pub(super) fn callers(&self, seeds: &[(String, String)], depth: usize) -> Vec<Caller> {
        if depth < 2 || seeds.is_empty() {
            return Vec::new();
        }
        let code_units = self.store.rows("code_units");
        let mut id_file: HashMap<&str, &str> = HashMap::new();
        let mut by_name: HashMap<&str, Vec<String>> = HashMap::new();
        let mut funcs: BTreeMap<&str, Vec<Unit>> = BTreeMap::new();
        let mut starts: HashMap<&str, usize> = HashMap::new();
        for u in code_units {
            let (Some(id), Some(file), Some(name)) = (
                u.get("id").and_then(|v| v.as_str()),
                u.get("file_path").and_then(|v| v.as_str()),
                u.get("name").and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            id_file.insert(id, file);
            if is_test_unit_row(u)
                || !matches!(
                    u.get("unit_type").and_then(|v| v.as_str()),
                    Some("function" | "async_function" | "method")
                )
            {
                continue;
            }
            by_name.entry(name).or_default().push(id.to_string());
            let start = u
                .get("line_start")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(1) as usize;
            let end = u
                .get("line_end")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as usize;
            funcs.entry(file).or_default().push(Unit {
                id,
                name,
                start,
                end,
            });
            starts.insert(id, start);
        }
        for ids in by_name.values_mut() {
            ids.sort();
            ids.dedup();
        }
        let types = type_files(code_units);
        let sources = self.sources();
        let mut resolver = RustResolver::new(sources.clone(), code_units, types.clone());
        let mut crates = crate::cargo::Crates::new(&self.project_dir);
        let mut texts: HashMap<&str, String> = HashMap::new();
        let mut uses: HashMap<String, HashMap<String, Vec<Vec<String>>>> = HashMap::new();
        let mut rust_uses: HashMap<String, HashMap<String, Vec<Vec<String>>>> = HashMap::new();
        let mut declared: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut file_sites: HashMap<&str, HashMap<String, CallSite>> = HashMap::new();
        let mut verdicts: HashMap<String, bool> = HashMap::new();
        let mut out: Vec<Caller> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        // (file, name, ids of that function, the changed function it leads to, the owner types
        // of the definitions meant — `None` for any).
        let mut frontier: Vec<Hop> = seeds
            .iter()
            .map(|(f, n)| {
                let ids: Vec<String> = funcs
                    .get(f.as_str())
                    .into_iter()
                    .flatten()
                    .filter(|u| u.name == n)
                    .map(|u| u.id.to_string())
                    .collect();
                let owners = self.changed_owners.get(&(f.clone(), n.clone())).cloned();
                // `GlyphAtlas::new` when one type's definition changed, else the bare name.
                let label = match owners
                    .as_ref()
                    .filter(|o| o.len() == 1)
                    .and_then(|o| o.iter().next())
                    .filter(|o| !o.is_empty())
                {
                    Some(owner) => format!("{owner}::{n}"),
                    None => n.clone(),
                };
                (f.clone(), n.clone(), ids, label, owners, f.clone())
            })
            .filter(|(_, _, ids, _, _, _)| !ids.is_empty())
            .collect();
        for (_, _, ids, _, _, _) in &frontier {
            seen.extend(ids.iter().cloned());
        }
        for hops in 1..depth {
            let mut next = Vec::new();
            for (file, name, ids, reaches, owners, reaches_file) in &frontier {
                let lang = extract::detect_language(file);
                let narrowing = matches!(lang, Some("rust" | "c" | "cpp"));
                let polyglot = super::polyglot_callers::is_polyglot(lang);
                let rust = lang == Some("rust");
                let candidates: Vec<&str> = if narrowing {
                    let own = crates.crate_of(file);
                    let text = texts.entry(file_key(&funcs, file)).or_insert_with(|| {
                        fs::read_to_string(sources.path(file)).unwrap_or_default()
                    });
                    // A private Rust function is called only from its module; pub(crate) only from its crate.
                    let reach = if rust {
                        ids.iter()
                            .filter_map(|i| starts.get(i.as_str()))
                            .map(|l| rust_reach(text, *l))
                            .max_by_key(|r| *r as u8)
                            .unwrap_or(Reach::Anywhere)
                    } else {
                        Reach::Anywhere
                    };
                    let mut c: Vec<&str> = funcs
                        .keys()
                        .copied()
                        .filter(|f| match reach {
                            Reach::Module => in_module(file, f),
                            Reach::Crate => crates.crate_of(f) == own,
                            Reach::Anywhere => {
                                extract::detect_language(f) == lang && crates.allows(f, file)
                            }
                        })
                        .collect();
                    c.sort_by_cached_key(|f| (*f != file.as_str(), crates.crate_of(f) != own));
                    c
                } else if polyglot {
                    let mut c: Vec<&str> = funcs
                        .keys()
                        .copied()
                        .filter(|f| {
                            super::polyglot_callers::same_polyglot_family(
                                extract::detect_language(f),
                                lang,
                            )
                        })
                        .collect();
                    c.sort_by_cached_key(|f| *f != file.as_str());
                    c
                } else {
                    funcs
                        .keys()
                        .copied()
                        .filter(|f| *f == file.as_str())
                        .collect()
                };
                let target_text_owned = if polyglot {
                    texts
                        .entry(file_key(&funcs, file))
                        .or_insert_with(|| {
                            fs::read_to_string(sources.path(file)).unwrap_or_default()
                        })
                        .clone()
                } else {
                    String::new()
                };
                let mut found: Vec<(String, String, usize)> = Vec::new();
                let matched = by_name.get(name.as_str()).cloned().unwrap_or_default();
                // Whether a call site in `cand` points at the changed function (C and C++: by file).
                // In its own file a call by that name is to it (`x.f()` there has nothing to narrow by).
                let mut points_here = |cand: &str, site: &CallSite, text: &str| -> bool {
                    if !narrowing || cand == file.as_str() {
                        return true;
                    }
                    let key = format!(
                        "{cand}|{name}|{:?}|{}|{}",
                        site.quals, site.method, site.free
                    );
                    if let Some(hit) = verdicts.get(&key) {
                        return *hit;
                    }
                    let file_uses = uses
                        .entry(cand.to_string())
                        .or_insert_with(|| use_paths(text));
                    let mut declares = |f: &str, ty: &str| {
                        declared
                            .entry(f.to_string())
                            .or_insert_with(|| {
                                declared_types(
                                    &fs::read_to_string(sources.path(f)).unwrap_or_default(),
                                )
                            })
                            .contains(ty)
                    };
                    let kept = narrow_by_call_site(
                        cand,
                        name,
                        matched.clone(),
                        Some(site),
                        file_uses,
                        &id_file,
                        &types,
                        &mut declares,
                    );
                    let hit = kept.iter().any(|k| ids.contains(k));
                    verdicts.insert(key, hit);
                    hit
                };
                'files: for cand in candidates {
                    let text = texts.entry(cand).or_insert_with(|| {
                        fs::read_to_string(sources.path(cand)).unwrap_or_default()
                    });
                    if polyglot {
                        let lang_str = lang.unwrap_or("");
                        let bare = name.rsplit('.').next().unwrap_or(name.as_str());
                        let binding = super::polyglot_callers::resolve_polyglot_binding(
                            cand,
                            text,
                            file,
                            &target_text_owned,
                            bare,
                            lang_str,
                        );
                        if !binding.reachable {
                            continue;
                        }
                        let call_names = binding.call_names(bare);
                        if !call_names.iter().any(|cn| text.contains(cn)) {
                            continue;
                        }
                        let lines: Vec<&str> = text.lines().collect();
                        for u in funcs.get(cand).into_iter().flatten() {
                            if ids.iter().any(|i| i == u.id) || u.end < u.start {
                                continue;
                            }
                            let body = lines
                                .iter()
                                .skip(u.start - 1)
                                .take(u.end + 1 - u.start)
                                .copied()
                                .collect::<Vec<_>>()
                                .join("\n");
                            if !call_names.iter().any(|cn| body.contains(cn)) {
                                continue;
                            }
                            if !super::polyglot_callers::polyglot_body_calls_target(
                                &body, lang_str, bare, &binding,
                            ) {
                                continue;
                            }
                            found.push((u.id.to_string(), u.name.to_string(), u.start));
                            if found.len() > MAX_CALLERS_PER_FUNCTION {
                                break 'files;
                            }
                        }
                        continue;
                    }
                    if !text.contains(name.as_str()) {
                        continue;
                    }
                    // One pass over the file first: most files that mention a name never call it.
                    let whole = file_sites.entry(cand).or_insert_with(|| call_sites(text));
                    let Some(any) = whole.get(name.as_str()) else {
                        continue;
                    };
                    // Rust is resolved per caller below, with its own `self` and locals.
                    if !rust && !points_here(cand, any, text) {
                        continue;
                    }
                    let lines: Vec<&str> = text.lines().collect();
                    for u in funcs.get(cand).into_iter().flatten() {
                        if ids.iter().any(|i| i == u.id) || u.end < u.start {
                            continue;
                        }
                        let body = lines
                            .iter()
                            .skip(u.start - 1)
                            .take(u.end + 1 - u.start)
                            .copied()
                            .collect::<Vec<_>>()
                            .join("\n");
                        if !body.contains(name.as_str()) {
                            continue;
                        }
                        let sites = call_sites_scoped(&body);
                        let Some(site) = sites.get(name.as_str()) else {
                            continue;
                        };
                        let hit = if rust {
                            let file_uses = rust_uses
                                .entry(cand.to_string())
                                .or_insert_with(|| use_paths(text));
                            let locals = local_types(&body);
                            let idents = type_idents(&body, file_uses);
                            let self_type = resolver.self_type_at(cand, u.start);
                            let ctx = Ctx {
                                file: cand,
                                uses: file_uses,
                                locals: &locals,
                                self_type: self_type.as_deref(),
                                idents: &idents,
                            };
                            // Resolved through a type or path, or named in the caller; by name only
                            // in the changed function's own file.
                            resolver
                                .resolve(&ctx, name, Some(site), &matched, &id_file)
                                .iter()
                                .any(|r| {
                                    ids.contains(&r.id)
                                        && (r.owner.is_empty()
                                            || owners.as_ref().is_none_or(|o| o.contains(&r.owner)))
                                        && (r.conf >= TYPE_MENTIONED || cand == file.as_str())
                                })
                        } else {
                            points_here(cand, site, text)
                        };
                        if !hit {
                            continue;
                        }
                        found.push((u.id.to_string(), u.name.to_string(), u.start));
                        if found.len() > MAX_CALLERS_PER_FUNCTION {
                            break 'files;
                        }
                    }
                }
                if found.len() > MAX_CALLERS_PER_FUNCTION {
                    continue;
                }
                for (id, caller, start) in found {
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    let cfile = id_file.get(id.as_str()).copied().unwrap_or("").to_string();
                    // The caller's own owner, so the next hop resolves through its type.
                    let owner = if extract::detect_language(&cfile) == Some("rust") {
                        resolver.self_type_at(&cfile, start).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let next_owners = (extract::detect_language(&cfile) == Some("rust"))
                        .then(|| [owner.clone()].into_iter().collect());
                    out.push(Caller {
                        id: id.clone(),
                        name: caller.clone(),
                        reaches: reaches.clone(),
                        reaches_file: reaches_file.clone(),
                        owner,
                        via: name.clone(),
                        hops,
                    });
                    next.push((
                        cfile,
                        caller,
                        vec![id],
                        reaches.clone(),
                        next_owners,
                        reaches_file.clone(),
                    ));
                }
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_visibility_bounds_where_callers_can_be() {
        let text = "pub fn open() {}\nfn helper() {}\npub(crate) fn shared() {}\nimpl Spec {\n    fn private(&self) {}\n    pub fn names(&self) {}\n}\nimpl Add for Vec3 {\n    fn add(self, o: Vec3) -> Vec3 { o }\n}\npub trait Twice {\n    fn twice(&self) -> f32 { 0.0 }\n}\n";
        let at = |name: &str| {
            text.lines()
                .position(|l| l.contains(&format!("fn {name}(")))
                .unwrap()
                + 1
        };
        assert_eq!(rust_reach(text, at("open")), Reach::Anywhere);
        assert_eq!(rust_reach(text, at("helper")), Reach::Module);
        assert_eq!(rust_reach(text, at("shared")), Reach::Crate);
        assert_eq!(rust_reach(text, at("private")), Reach::Module);
        assert_eq!(rust_reach(text, at("names")), Reach::Anywhere);
        // Trait methods have no `pub` but are callable wherever the trait is.
        assert_eq!(rust_reach(text, at("add")), Reach::Anywhere);
        assert_eq!(rust_reach(text, at("twice")), Reach::Anywhere);
        assert!(
            in_module("src/geom.rs", "src/geom/shapes.rs")
                && in_module("src/a/mod.rs", "src/a/b.rs")
        );
        assert!(
            !in_module("src/geom.rs", "src/solve.rs") && in_module("src/lib.rs", "src/solve.rs")
        );
    }
}
