//! Checks at build time what the compiler does not: the C function `src/i18n.rs` declares by
//! hand against libintl.h, that no other file declares one, and puts the third-party
//! license texts where the binary includes them. librclone is built by librse.

use std::env;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    check_rust_decls();
    check_crate_roots();
    check_sources();
    third_party_licenses();

    if env_or_panic("CARGO_CFG_TARGET_OS") == "linux"
        && env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "gnu")
    {
        check_libintl(target_cc("linux", "").as_deref().unwrap_or("cc"));
    }
}

/// The declaration `src/i18n.rs` writes by hand for glibc targets, as libintl.h has it.
const EXPECTED_LIBINTL: &str =
    "extern char *bind_textdomain_codeset (const char *__domainname, const char *__codeset)";

/// The same declarations as Rust has them, in each file that writes them: each C one above
/// is checked against its header, and these against the files, so that neither side can
/// change alone. They are compared as tokens with the attributes before them, comments and
/// doc comments aside, and each file must have exactly these `extern` blocks, of any ABI,
/// and these structs of the names given: a copy in disabled code, or a block of its own,
/// fails the build too; one in a comment or a string is no declaration. Tokens are not
/// what names resolve to, nor what macros expand to: each file also has the compiler check
/// its declarations against types written by absolute paths (`::core::ffi::c_char`), in
/// a `const _` item listed here too, so that it cannot go either; a second declaration of
/// one of these functions that a macro writes, anywhere in the crate, the lint
/// `clashing_extern_declarations` forbids, and one in another crate of the package
/// [`check_sources`] finds.
const RUST_DECLS: [(&str, &[&str]); 1] = [(
    "src/i18n.rs",
    &[
        r#"unsafe extern "C" {
                fn bind_textdomain_codeset(
                    domain: *const libc::c_char,
                    codeset: *const libc::c_char,
                ) -> *mut libc::c_char;
            }"#,
        r#"const _: () = {
                let _: unsafe extern "C" fn(
                    *const ::core::ffi::c_char,
                    *const ::core::ffi::c_char,
                ) -> *mut ::core::ffi::c_char = bind_textdomain_codeset;
            };"#,
    ],
)];

/// The C compiler for cgo: `CC_<target>` or `TARGET_CC` as the cc crate reads them, else
/// for a cross build the usual cross compiler. Go splits `CC` on spaces, so it may carry
/// flags.
fn target_cc(goos: &str, goarch: &str) -> Option<String> {
    let target = env_or_panic("TARGET");
    for name in
        [format!("CC_{target}"), format!("CC_{}", target.replace('-', "_")), "TARGET_CC".into()]
    {
        println!("cargo:rerun-if-env-changed={name}");
        if let Ok(cc) = env::var(&name) {
            return Some(cc);
        }
    }
    if env_or_panic("HOST") == target {
        return None;
    }
    // Apple's clang builds for every macOS architecture.
    if goos == "darwin" {
        return Some(format!("clang -arch {}", if goarch == "amd64" { "x86_64" } else { goarch }));
    }
    // The GNU triple's names: `i686` for any x86, `arm` with its ABI (`gnueabihf`).
    let arch = match env_or_panic("CARGO_CFG_TARGET_ARCH").as_str() {
        "x86" => "i686".to_owned(),
        arch => arch.to_owned(),
    };
    let env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let abi = env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default();
    let env = if env == "musl" { "musl" } else { "gnu" };
    Some(format!("{arch}-linux-{env}{abi}-gcc"))
}

/// Checks the declaration `src/i18n.rs` writes by hand against libintl.h, as the target's
/// C compiler `cc` (which may carry flags) reads it.
fn check_libintl(cc: &str) {
    let mut words = cc.split_whitespace();
    let program = words.next().unwrap_or("cc");
    let mut child = Command::new(program)
        .args(words)
        .args(["-E", "-P", "-x", "c", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot run `{cc}` to read libintl.h: {e}"));
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"#include <libintl.h>\n");
    }
    let out = child.wait_with_output().unwrap_or_else(|e| panic!("{cc}: {e}"));
    assert!(out.status.success(), "`{cc}` could not read libintl.h");
    // Spacing aside: the preprocessor joins the lines of a declaration its own way.
    let squeeze = |s: &str| s.split_whitespace().collect::<String>();
    assert!(
        squeeze(&String::from_utf8_lossy(&out.stdout)).contains(&squeeze(EXPECTED_LIBINTL)),
        "libintl.h does not match the hand-written FFI in src/i18n.rs: expected\n  \
         {EXPECTED_LIBINTL}"
    );
}

/// Checks that the files that declare C functions by hand still declare them as
/// [`RUST_DECLS`] has them, and nothing else in an `extern "C"` block.
fn check_rust_decls() {
    let tokens = |text: &str, what: &str| {
        text.parse::<TokenStream>().unwrap_or_else(|e| panic!("{what}: cannot read: {e}"))
    };
    for (file, decls) in RUST_DECLS {
        println!("cargo:rerun-if-changed={file}");
        let text =
            fs::read_to_string(file).unwrap_or_else(|e| panic!("cannot read \"{file}\": {e}"));
        let mut expected: Vec<String> =
            decls.iter().map(|d| render(&tokens(d, "build.rs"))).collect();
        let structs: Vec<String> = expected.iter().filter_map(|d| struct_name(d)).collect();
        let mut found = Vec::new();
        declarations(tokens(&text, file), &structs, true, &mut found);
        expected.sort();
        found.sort();
        assert!(
            found == expected,
            "{file} declares, outside comments:\n  {}\nbut build.rs expects:\n  {}\nChange both, \
             and the C declaration build.rs checks it against.",
            found.join("\n  "),
            expected.join("\n  ")
        );
    }
}

/// A declaration's tokens as text, without doc comments, spaced as proc-macro2 prints them.
fn render(tokens: &TokenStream) -> String {
    undocumented(tokens.clone()).to_string()
}

/// `tokens` without `#[doc = …]` attributes (what `///` comments are as tokens), at any depth.
fn undocumented(tokens: TokenStream) -> TokenStream {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    let mut kept = Vec::new();
    let mut i = 0;
    while i < trees.len() {
        // `#[doc = …]`, or `#![doc = …]` for `//!`.
        let bang = matches!(trees.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '!');
        let at = if bang { i + 2 } else { i + 1 };
        if let (TokenTree::Punct(p), Some(TokenTree::Group(g))) = (&trees[i], trees.get(at))
            && p.as_char() == '#'
            && g.delimiter() == Delimiter::Bracket
            && matches!(g.stream().into_iter().next(), Some(TokenTree::Ident(id)) if id == "doc")
        {
            i = at + 1;
            continue;
        }
        kept.push(match &trees[i] {
            TokenTree::Group(g) => {
                let mut inner = Group::new(g.delimiter(), undocumented(g.stream()));
                inner.set_span(g.span());
                TokenTree::Group(inner)
            }
            other => other.clone(),
        });
        i += 1;
    }
    kept.into_iter().collect()
}

/// The name of the struct `decl` declares, if it is one.
fn struct_name(decl: &str) -> Option<String> {
    let trees: Vec<TokenTree> = decl.parse::<TokenStream>().ok()?.into_iter().collect();
    trees.windows(2).find_map(|w| match w {
        [TokenTree::Ident(kw), TokenTree::Ident(name)] if kw == "struct" => Some(name.to_string()),
        _ => None,
    })
}

/// Adds to `found`, rendered, every `extern` block in `tokens`, whatever its ABI (with
/// `unsafe` and the attributes before it), and every struct named in `structs` (with its
/// visibility and the attributes before it), at any depth: in a function's body, a module,
/// or code a `cfg` leaves out, so that a copy there counts as one more; and every
/// `const _` item, with the attributes before it, when `consts`. What a name resolves to (a `use … as`
/// renaming a type) and what a macro expands to the compiler checks, in those items.
fn declarations(tokens: TokenStream, structs: &[String], consts: bool, found: &mut Vec<String>) {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    let ident =
        |i: usize, name: &str| matches!(trees.get(i), Some(TokenTree::Ident(id)) if id == name);
    // Where the item that has its keyword at `i` starts: `before` steps back over the
    // tokens that may come right before that keyword, then over the attributes.
    let start = |i: usize, before: &dyn Fn(usize) -> usize| {
        let mut start = before(i);
        while start >= 2
            && matches!(&trees[start - 2], TokenTree::Punct(p) if p.as_char() == '#')
            && matches!(&trees[start - 1], TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket)
        {
            start -= 2;
        }
        start
    };
    let unsafe_before = |i: usize| if i > 0 && ident(i - 1, "unsafe") { i - 1 } else { i };
    // `pub`, or `pub(crate)` and the like.
    let visibility_before = |i: usize| {
        let restricted = i >= 2
            && ident(i - 2, "pub")
            && matches!(&trees[i - 1], TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis);
        if restricted {
            i - 2
        } else if i > 0 && ident(i - 1, "pub") {
            i - 1
        } else {
            i
        }
    };
    let brace =
        |t: &TokenTree| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace);
    for (i, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Ident(id) if id == "extern" => {
                // `extern "<ABI>" {`, or `extern {`; not `extern crate`, nor `extern "C" fn`.
                let body = match trees.get(i + 1) {
                    Some(TokenTree::Literal(_)) => i + 2,
                    _ => i + 1,
                };
                if trees.get(body).is_some_and(brace) {
                    let from = start(i, &unsafe_before);
                    found.push(render(&trees[from..=body].iter().cloned().collect()));
                }
            }
            TokenTree::Ident(id) if id == "struct" => {
                if let Some(TokenTree::Ident(name)) = trees.get(i + 1)
                    && structs.iter().any(|s| name == s)
                {
                    let end = trees[i..]
                        .iter()
                        .position(|t| {
                            brace(t) || matches!(t, TokenTree::Punct(p) if p.as_char() == ';')
                        })
                        .map_or(trees.len() - 1, |n| i + n);
                    let from = start(i, &visibility_before);
                    found.push(render(&trees[from..=end].iter().cloned().collect()));
                }
            }
            // `const _: … ;`, the compiler's check of the declarations.
            TokenTree::Ident(id) if consts && id == "const" && ident(i + 1, "_") => {
                let end = trees[i..]
                    .iter()
                    .position(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ';'))
                    .map_or(trees.len() - 1, |n| i + n);
                let from = start(i, &|i| i);
                found.push(render(&trees[from..=end].iter().cloned().collect()));
            }
            TokenTree::Group(g) => declarations(g.stream(), structs, consts, found),
            _ => {}
        }
    }
}

/// The directories of the package's Rust code: the library, its binary and anything else
/// in `src/`, and the integration tests, each a crate of its own.
const SOURCES: [&str; 4] = ["src", "tests", "benches", "examples"];

/// Checks that no other file declares a C function: each crate in the package could declare
/// one of librclone's anew, which neither the files [`RUST_DECLS`] checks nor the lint
/// against clashing declarations, which sees one crate, would catch; and that no `#[path]`
/// makes a module of another file than its name says, so that the files checked are those
/// built, but for a test module (`#[cfg(test)]` before it).
fn check_sources() {
    fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, files);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    // The inside of the attribute that starts at `i` (`path = "x.rs"` for `#[path = "x.rs"]`).
    fn attribute(trees: &[TokenTree], i: usize) -> Option<String> {
        match (trees.get(i), trees.get(i + 1)) {
            (Some(TokenTree::Punct(p)), Some(TokenTree::Group(g)))
                if p.as_char() == '#' && g.delimiter() == Delimiter::Bracket =>
            {
                Some(g.stream().to_string())
            }
            _ => None,
        }
    }
    fn path_attribute(tokens: TokenStream) -> bool {
        let trees: Vec<TokenTree> = tokens.into_iter().collect();
        let path = |i| attribute(&trees, i).is_some_and(|a| a.starts_with("path "));
        let test = |i: usize| i >= 2 && attribute(&trees, i - 2).as_deref() == Some("cfg (test)");
        (0..trees.len()).any(|i| path(i) && !test(i))
            || trees.iter().any(|t| matches!(t, TokenTree::Group(g) if path_attribute(g.stream())))
    }
    let mut files = Vec::new();
    for dir in SOURCES {
        println!("cargo:rerun-if-changed={dir}");
        rust_files(Path::new(dir), &mut files);
    }
    files.sort();
    for file in files {
        let name = file.to_string_lossy().into_owned();
        let text =
            fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read \"{name}\": {e}"));
        let tokens =
            text.parse::<TokenStream>().unwrap_or_else(|e| panic!("{name}: cannot read: {e}"));
        assert!(
            !path_attribute(tokens.clone()),
            "\"{name}\" has a `#[path]` outside a test module"
        );
        if RUST_DECLS.iter().any(|(checked, _)| name == *checked) {
            continue;
        }
        let mut found = Vec::new();
        declarations(tokens, &[], false, &mut found);
        assert!(
            found.is_empty(),
            "{name} declares C functions, which build.rs checks only in the files of \
             RUST_DECLS:\n  {}",
            found.join("\n  ")
        );
    }
}

/// The crate roots, where an `extern crate … as core` would make `::core` in the checks of
/// [`RUST_DECLS`] another crate: they must have no `extern crate` at all.
const CRATE_ROOTS: [&str; 2] = ["src/lib.rs", "src/main.rs"];

fn check_crate_roots() {
    fn has_extern_crate(tokens: TokenStream) -> bool {
        let trees: Vec<TokenTree> = tokens.into_iter().collect();
        trees.windows(2).any(|w| {
            matches!(w, [TokenTree::Ident(a), TokenTree::Ident(b)] if a == "extern" && b == "crate")
        }) || trees.iter().any(|t| matches!(t, TokenTree::Group(g) if has_extern_crate(g.stream())))
    }
    for file in CRATE_ROOTS {
        println!("cargo:rerun-if-changed={file}");
        let text =
            fs::read_to_string(file).unwrap_or_else(|e| panic!("cannot read \"{file}\": {e}"));
        let tokens =
            text.parse::<TokenStream>().unwrap_or_else(|e| panic!("{file}: cannot read: {e}"));
        assert!(
            !has_extern_crate(tokens),
            "{file} has an `extern crate`, which could rename `core` for the checks of the \
             declarations in build.rs's RUST_DECLS"
        );
    }
}

fn env_or_panic(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("`{name}` is not set"))
}

/// Puts the third-party license texts into `OUT_DIR/third-party-licenses.txt`, for
/// `include_str!`: the file `THIRD_PARTY_LICENSES` names, or nothing.
fn third_party_licenses() {
    use std::path::{Path, PathBuf};
    use std::{env, fs};

    println!("cargo:rerun-if-env-changed=THIRD_PARTY_LICENSES");
    let out_dir = env::var_os("OUT_DIR").unwrap_or_else(|| panic!("cargo sets `OUT_DIR`"));
    let out = PathBuf::from(out_dir).join("third-party-licenses.txt");
    let texts = match env::var_os("THIRD_PARTY_LICENSES") {
        Some(path) => {
            let path = Path::new(&path);
            println!("cargo:rerun-if-changed={}", path.display());
            let texts = fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("THIRD_PARTY_LICENSES: {}: {e}", path.display()));
            assert!(!texts.trim().is_empty(), "THIRD_PARTY_LICENSES: {} is empty", path.display());
            texts
        }
        None => String::new(),
    };
    fs::write(&out, texts).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
}
