fn main() {
    let manifest_dir = std::path::PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR should be set"),
    );

    // Step 7.2: generate Rust FlatBuffers bindings from the runtime schema.
    flatbuffers_build::BuilderOptions::new_with_files(["../../schema/kineto_runtime.fbs"])
        .compile()
        .expect("flatc --rust failed for kineto_runtime.fbs");

    let schema = std::fs::read_to_string("../../schema/kineto_runtime.fbs")
        .expect("kineto_runtime.fbs should be readable");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set"));
    std::fs::write(out_dir.join("float_walk.rs"), float_walk::generate(&schema))
        .expect("float_walk.rs should be writable");

    println!("cargo:rerun-if-changed=../../schema/kineto_runtime.fbs");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/ffi/c.rs");
    println!("cargo:rerun-if-changed=cbindgen.toml");

    // Step 7.10: generate the public C ABI header consumed by Swift/Dart.
    let config = cbindgen::Config::from_file(manifest_dir.join("cbindgen.toml"))
        .expect("cbindgen.toml should load");
    cbindgen::Builder::new()
        .with_crate(&manifest_dir)
        .with_config(config)
        .generate()
        .expect("cbindgen failed for kineto_engine")
        .write_to_file(manifest_dir.join("kineto_engine.h"));
}

/// Generates `walk_document`, which hands every float in a document to a
/// callback, from the schema itself. A field added to the schema is covered
/// without anyone remembering to add it to a check.
mod float_walk {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fmt::Write as _;

    struct Declaration {
        kind: String,
        /// `(name, type)` for tables and structs, `(variant, "")` for unions.
        fields: Vec<(String, String)>,
    }

    pub fn generate(schema: &str) -> String {
        let declarations = parse(schema);

        // Which types hold a float, directly or through another type.
        let mut with_floats: BTreeSet<&str> = BTreeSet::new();
        loop {
            let before = with_floats.len();
            for (name, declaration) in &declarations {
                if declaration.fields.iter().any(|(field, ty)| {
                    let ty = if declaration.kind == "union" { field } else { element(ty) };
                    ty == "float" || with_floats.contains(ty)
                }) {
                    with_floats.insert(name);
                }
            }
            if with_floats.len() == before {
                break;
            }
        }
        assert!(with_floats.contains("Document"), "the schema parser found no floats");

        let mut out = String::new();
        for (name, declaration) in &declarations {
            if declaration.kind == "union" || !with_floats.contains(name.as_str()) {
                continue;
            }
            let is_struct = declaration.kind == "struct";
            let argument = if is_struct { format!("&k::{name}") } else { format!("k::{name}<'_>") };
            writeln!(
                out,
                "fn walk_{}(t: {argument}, f: &mut dyn FnMut(&'static str, f32) -> bool) -> bool {{",
                snake(name)
            )
            .unwrap();
            for (field, ty) in &declaration.fields {
                let accessor = if field == "loop" { "loop_" } else { field };
                let label = format!("{name}.{field}");
                let inner = element(ty);
                let is_list = ty.starts_with('[');
                if inner == "float" {
                    if is_list {
                        writeln!(out, "    if let Some(v) = t.{accessor}() {{ if !v.iter().all(|x| f(\"{label}\", x)) {{ return false; }} }}").unwrap();
                    } else {
                        writeln!(out, "    if !f(\"{label}\", t.{accessor}()) {{ return false; }}").unwrap();
                    }
                    continue;
                }
                if !with_floats.contains(inner) {
                    continue;
                }
                let target = &declarations[inner];
                if target.kind == "union" {
                    for (variant, _) in &target.fields {
                        if with_floats.contains(variant.as_str()) {
                            let variant = snake(variant);
                            writeln!(out, "    if let Some(v) = t.{accessor}_as_{variant}() {{ if !walk_{variant}(v, f) {{ return false; }} }}").unwrap();
                        }
                    }
                } else if is_list {
                    writeln!(out, "    if let Some(v) = t.{accessor}() {{ if !v.iter().all(|x| walk_{}(x, f)) {{ return false; }} }}", snake(inner)).unwrap();
                } else if is_struct {
                    writeln!(out, "    if !walk_{}(t.{accessor}(), f) {{ return false; }}", snake(inner)).unwrap();
                } else {
                    writeln!(out, "    if let Some(v) = t.{accessor}() {{ if !walk_{}(v, f) {{ return false; }} }}", snake(inner)).unwrap();
                }
            }
            writeln!(out, "    true\n}}").unwrap();
        }
        out
    }

    fn parse(schema: &str) -> BTreeMap<String, Declaration> {
        let source: String = schema
            .lines()
            .map(|line| line.split("//").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        let mut declarations = BTreeMap::new();
        for block in source.split('}') {
            let Some((head, body)) = block.split_once('{') else {
                continue;
            };
            // What precedes the last `;` is a statement such as `namespace`.
            let mut words = head.rsplit(';').next().unwrap_or_default().split_whitespace();
            let (Some(kind), Some(name)) = (words.next(), words.next()) else {
                continue;
            };
            let fields = match kind {
                "table" | "struct" => body
                    .split(';')
                    .filter_map(|field| {
                        let (name, rest) = field.split_once(':')?;
                        let ty = rest.split(['=', '(']).next()?;
                        Some((name.trim().to_owned(), ty.trim().to_owned()))
                    })
                    .collect(),
                "union" => body
                    .split(',')
                    .map(str::trim)
                    .filter(|variant| !variant.is_empty())
                    .map(|variant| (variant.to_owned(), String::new()))
                    .collect(),
                _ => continue,
            };
            declarations.insert(name.to_owned(), Declaration { kind: kind.to_owned(), fields });
        }
        declarations
    }

    /// The element type of a list, or the type itself.
    fn element(ty: &str) -> &str {
        ty.trim_start_matches('[').trim_end_matches(']').trim()
    }

    /// `KFKeyframe` → `kfkeyframe`, `DropShadow` → `drop_shadow`: flatc's rule
    /// for union accessors.
    fn snake(name: &str) -> String {
        let mut out = String::new();
        let mut previous_lower = false;
        for ch in name.chars() {
            if ch.is_ascii_uppercase() && previous_lower {
                out.push('_');
            }
            previous_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
            out.push(ch.to_ascii_lowercase());
        }
        out
    }
}
