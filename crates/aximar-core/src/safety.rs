use std::path::Path;

use crate::catalog::doc_index::maxima_userdir;
use crate::catalog::packages::PackageCatalog;
use crate::maxima::code_spans::{spans, Span};
use crate::notebook::Notebook;

/// Who decides whether dangerous calls may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustMode {
    /// The desktop app, and MCP connected to it: the notebook's trust flag
    /// decides, and the user can trust the notebook from the window.
    Interactive,
    /// Standalone MCP: no one to ask, so dangerous calls run only when the
    /// server was started with `--allow-dangerous`.  Batch runs
    /// (`aximar-mcp run`) pass `allow_dangerous: true`: running the command
    /// is the decision to run the notebook.
    Headless { allow_dangerous: bool },
}

/// Whether input may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustDecision {
    Allowed,
    /// The input calls these dangerous functions, and the mode doesn't allow them.
    NeedsTrust {
        functions: Vec<String>,
    },
}

/// The one trust check for cells, run-all and expressions, from either
/// front end.  A trusted notebook (interactive) or `--allow-dangerous`
/// (headless) allows everything; otherwise any dangerous call blocks the run.
///
/// The check reads `input` as input preparation will send it
/// ([`crate::evaluation::translate_input`]): `load(linearalgebra)` passes
/// because it runs as `load("linearalgebra")`, and `sys\u{200B}tem(` or
/// full-width `ｓｙｓｔｅｍ(` is blocked because it runs as `system(`.
pub fn check_trust(
    notebook: &Notebook,
    input: &str,
    packages: &PackageCatalog,
    mode: TrustMode,
) -> TrustDecision {
    let allowed = match mode {
        TrustMode::Interactive => notebook.trusted(),
        TrustMode::Headless { allow_dangerous } => allow_dangerous,
    };
    if allowed {
        return TrustDecision::Allowed;
    }
    // Input that Unicode translation refuses never runs; check it as written
    let prepared = crate::evaluation::translate_input(input, packages)
        .unwrap_or_else(|_| quote_package_loads(input, packages));
    let functions: Vec<String> = detect_dangerous_calls(&prepared, Some(packages))
        .into_iter()
        .map(|call| call.function_name)
        .collect();
    if functions.is_empty() {
        TrustDecision::Allowed
    } else {
        TrustDecision::NeedsTrust { functions }
    }
}

/// A message for a run the trust check blocked: the blocked functions and
/// what each does, then `remedy`, which says what would let them run where
/// the message is shown.  When `load` is blocked, the message ends with how
/// to load a package.
pub fn blocked_message(functions: &[String], remedy: &str) -> String {
    let calls: Vec<String> = functions
        .iter()
        .map(|name| match describe(name) {
            Some(what) => format!("{name} ({what})"),
            None => name.clone(),
        })
        .collect();
    let plural = if functions.len() == 1 { "" } else { "s" };
    let mut message = format!(
        "Blocked dangerous call{plural}: {}. {remedy}",
        calls.join(", ")
    );
    if functions.iter().any(|name| name == "load") {
        message.push_str(LOAD_HINT);
    }
    message
}

/// How to load a package without trust, added to a message when `load` is
/// blocked.
const LOAD_HINT: &str = " To load a Maxima share package or a package installed with mxpm, \
     quote its name, as in load(\"linearalgebra\").";

/// What the dangerous function `name` does.
fn describe(name: &str) -> Option<&'static str> {
    if name == "load" {
        return Some(LOAD_DESCRIPTION);
    }
    DANGEROUS_FUNCTIONS
        .iter()
        .find(|(function, _)| *function == name)
        .map(|(_, what)| *what)
}

const LOAD_DESCRIPTION: &str = "loads a file that is not a known package";

/// Quote the name in `load(name)` when `name` is a bare symbol naming a
/// package the trust check accepts in quotes: one in the package catalog, a
/// file in Maxima's share directory, or a package mxpm installed.
///
/// `load` evaluates its argument, so a bare symbol could hold any file name
/// (`linearalgebra: "/tmp/evil.mac"$ load(linearalgebra)$`).  The quoted
/// literal ignores any value, so the rewritten call loads the package the
/// name says.  Other arguments, and text in strings and comments, are left
/// alone.  A bare symbol that names no known package stays as written, and
/// the trust check blocks it.
pub fn quote_package_loads(input: &str, packages: &PackageCatalog) -> String {
    quote_package_loads_in(input, Some(packages), maxima_userdir().as_deref())
}

fn quote_package_loads_in(
    input: &str,
    packages: Option<&PackageCatalog>,
    userdir: Option<&Path>,
) -> String {
    let mut out = String::with_capacity(input.len());
    for span in spans(input) {
        match span {
            Span::Code(code) => quote_in_code(code, packages, userdir, &mut out),
            Span::Text(text) => out.push_str(text),
        }
    }
    out
}

/// Append `code`, a piece with no strings or comments, to `out`, quoting
/// the name in each `load(name)` of a known package.
fn quote_in_code(
    code: &str,
    packages: Option<&PackageCatalog>,
    userdir: Option<&Path>,
    out: &mut String,
) {
    let bytes = code.as_bytes();
    let mut copied = 0;
    let mut i = 0;
    while let Some(found) = code[i..].find("load") {
        let start = i + found;
        i = start + 4;
        // `load` must be a whole name: not part of `upload`, `%load`,
        // `?load` (a Lisp function) or a name with non-ASCII letters
        if start > 0 && is_name_byte(bytes[start - 1]) {
            continue;
        }
        let Some((name, end)) = bare_load_argument(code, i) else {
            continue;
        };
        if !is_known_load_target(name, packages, userdir) {
            continue;
        }
        let name_start = end - name.len();
        out.push_str(&code[copied..name_start]);
        out.push('"');
        out.push_str(name);
        out.push('"');
        copied = end;
        i = end;
    }
    out.push_str(&code[copied..]);
}

/// A byte that can join `load` into a longer name, or mark it as a Lisp
/// call or an escaped name.
fn is_name_byte(b: u8) -> bool {
    is_word_char(b) || b == b'%' || b == b'?' || b == b'\\' || !b.is_ascii()
}

/// When `code[from..]` is `(name)`, with optional whitespace, and `name` is
/// a plain ASCII symbol, return `name` and the offset just past it.
fn bare_load_argument(code: &str, from: usize) -> Option<(&str, usize)> {
    let rest = &code[from..];
    let after_paren = rest.trim_start().strip_prefix('(')?;
    let arg = after_paren.trim_start();
    let len = arg
        .bytes()
        .take_while(|&b| b.is_ascii_alphanumeric() || b == b'_')
        .count();
    let name = &arg[..len];
    if name.is_empty() || name.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    if !arg[len..].trim_start().starts_with(')') {
        return None;
    }
    let end = code.len() - arg.len() + len;
    Some((name, end))
}

/// A dangerous function call detected in Maxima input.
#[derive(Debug, Clone, PartialEq)]
pub struct DangerousCall {
    pub function_name: String,
    pub description: String,
}

/// Functions that are always dangerous (OS interaction, file I/O).
const DANGEROUS_FUNCTIONS: &[(&str, &str)] = &[
    ("system", "executes shell commands"),
    ("batch", "loads and executes a file"),
    ("batchload", "loads and executes a file"),
    ("writefile", "writes to a file"),
    ("appendfile", "appends to a file"),
    ("closefile", "closes a file handle"),
    ("stringout", "writes expressions to a file"),
    ("with_stdout", "redirects output to a file"),
    ("save", "saves session data to a file"),
    ("store", "stores function definitions to a file"),
];

/// Detect dangerous function calls in Maxima input.
///
/// When `packages` is provided, `load("known_package")` calls are considered
/// safe and not flagged, and so are loads of files shipped in Maxima's share
/// directory (`load("orthopoly")`, `load("ctensor")`) and packages installed
/// with mxpm in the Maxima user directory (see [`is_mxpm_package`]).  Other
/// `load()` arguments are flagged.
pub fn detect_dangerous_calls(
    input: &str,
    packages: Option<&PackageCatalog>,
) -> Vec<DangerousCall> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // Check each dangerous function
    for &(name, description) in DANGEROUS_FUNCTIONS {
        if has_function_call(input, name) && seen.insert(name) {
            results.push(DangerousCall {
                function_name: name.to_string(),
                description: description.to_string(),
            });
        }
    }

    // Smart load() detection
    if has_function_call(input, "load") {
        let is_dangerous = check_load_calls(input, packages, maxima_userdir().as_deref());
        if is_dangerous && seen.insert("load") {
            results.push(DangerousCall {
                function_name: "load".to_string(),
                description: LOAD_DESCRIPTION.to_string(),
            });
        }
    }

    results
}

/// Check if `input` contains a function call like `name(`.
fn has_function_call(input: &str, name: &str) -> bool {
    let bytes = input.as_bytes();
    let name_bytes = name.as_bytes();
    let name_len = name_bytes.len();

    for i in 0..bytes.len() {
        // Check word boundary before the name
        if i > 0 && is_word_char(bytes[i - 1]) {
            continue;
        }
        // Check if the name matches at this position
        if i + name_len > bytes.len() {
            break;
        }
        if &bytes[i..i + name_len] != name_bytes {
            continue;
        }
        // Check for `(` after optional whitespace
        let rest = &input[i + name_len..];
        let trimmed = rest.trim_start();
        if trimmed.starts_with('(') {
            return true;
        }
    }
    false
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Check if any `load()` call in the input loads an unknown (non-package) file.
/// Returns `true` if at least one load call is dangerous.
///
/// `userdir` is the Maxima user directory to look for mxpm packages in.
fn check_load_calls(
    input: &str,
    packages: Option<&PackageCatalog>,
    userdir: Option<&Path>,
) -> bool {
    // Extract string arguments from load("...") calls
    let bytes = input.as_bytes();
    let load_bytes = b"load";

    for i in 0..bytes.len() {
        if i > 0 && is_word_char(bytes[i - 1]) {
            continue;
        }
        if i + 4 > bytes.len() || &bytes[i..i + 4] != load_bytes {
            continue;
        }
        let rest = &input[i + 4..];
        let trimmed = rest.trim_start();
        if !trimmed.starts_with('(') {
            continue;
        }
        // Found load( — extract string argument
        let after_paren = trimmed[1..].trim_start();
        if let Some(arg) = extract_string_arg(after_paren) {
            if !is_known_load_target(&arg, packages, userdir) {
                return true;
            }
        } else {
            // Non-string argument (variable, expression) — flag as dangerous
            return true;
        }
    }
    false
}

/// Whether `load("name")` loads a known package: one in the package
/// catalog, a file in Maxima's share directory, or a package mxpm installed
/// under `userdir`.
fn is_known_load_target(
    name: &str,
    packages: Option<&PackageCatalog>,
    userdir: Option<&Path>,
) -> bool {
    let known =
        packages.is_some_and(|catalog| catalog.get(name).is_some() || catalog.is_share_file(name));
    known || userdir.is_some_and(|dir| is_mxpm_package(name, dir))
}

/// Whether `name` is a package installed with mxpm under `userdir`.
///
/// mxpm installs each package into `<userdir>/<package>/` and writes a
/// `.mxpm.json` there.  A name counts when it is such a package
/// (`load("numerics")`), or a `.mac` or `.lisp` file at the top of one, which
/// is how packages ship companions (`load("numerics-optimize")` from
/// `numerics/`).  Maxima's default search path covers `<userdir>/**/*.mac`
/// and `.lisp` but not the notebook's folder, so a file beside the notebook
/// cannot stand in for the package.  Only plain names qualify, so no path
/// can point elsewhere.
fn is_mxpm_package(name: &str, userdir: &Path) -> bool {
    let plain = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !plain {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(userdir) else {
        return false;
    };
    entries.flatten().map(|entry| entry.path()).any(|dir| {
        dir.join(".mxpm.json").is_file()
            && (dir.file_name().is_some_and(|n| n == name)
                || dir.join(format!("{name}.mac")).is_file()
                || dir.join(format!("{name}.lisp")).is_file())
    })
}

/// Extract a string literal from the start of `s`, e.g. `"foo")...` → Some("foo").
fn extract_string_arg(s: &str) -> Option<String> {
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return Some(rest[..end].to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notebook(trusted: bool) -> Notebook {
        let mut nb = Notebook::new();
        nb.set_trusted(trusted);
        nb
    }

    fn check(trusted: bool, input: &str, mode: TrustMode) -> TrustDecision {
        check_trust(&notebook(trusted), input, &PackageCatalog::load(), mode)
    }

    fn needs(functions: &[&str]) -> TrustDecision {
        TrustDecision::NeedsTrust {
            functions: functions.iter().map(|f| f.to_string()).collect(),
        }
    }

    #[test]
    fn interactive_follows_the_notebook_trust_flag() {
        let mode = TrustMode::Interactive;
        assert_eq!(check(true, "system(\"ls\");", mode), TrustDecision::Allowed);
        assert_eq!(check(false, "system(\"ls\");", mode), needs(&["system"]));
        assert_eq!(
            check(false, "load(\"helpers.mac\");", mode),
            needs(&["load"])
        );
        assert_eq!(
            check(false, "integrate(x^2, x);", mode),
            TrustDecision::Allowed
        );
    }

    #[test]
    fn the_check_reads_the_text_unicode_translation_sends() {
        // Translation drops invisible characters and maps full-width
        // letters, so each of these runs as system("id")
        let mode = TrustMode::Interactive;
        for hidden in [
            "sys\u{200B}tem(\"id\")$",
            "sys\u{2060}tem(\"id\")$",
            "sys\u{00AD}tem(\"id\")$",
            "\u{FF53}\u{FF59}\u{FF53}\u{FF54}\u{FF45}\u{FF4D}(\"id\")$",
        ] {
            assert_eq!(check(false, hidden, mode), needs(&["system"]), "{hidden:?}");
        }
    }

    #[test]
    fn a_load_hidden_from_the_quoting_is_quoted_after_translation() {
        // load\u{200B}(name) only becomes a call to load in translation, so
        // it must still run as load("linearalgebra"), whatever the symbol holds
        let input = "linearalgebra: \"/tmp/e.mac\"$ load\u{200B}(linearalgebra)$";
        let packages = PackageCatalog::load();
        let sent = crate::evaluation::translate_input(input, &packages).unwrap();
        assert!(sent.contains("load(\"linearalgebra\")"), "{sent}");
        assert_eq!(
            check(false, input, TrustMode::Interactive),
            TrustDecision::Allowed
        );
    }

    #[test]
    fn headless_ignores_the_notebook_and_follows_allow_dangerous() {
        let blocked = TrustMode::Headless {
            allow_dangerous: false,
        };
        let allowed = TrustMode::Headless {
            allow_dangerous: true,
        };
        assert_eq!(check(true, "system(\"ls\");", blocked), needs(&["system"]));
        assert_eq!(check(false, "system(\"ls\");", blocked), needs(&["system"]));
        assert_eq!(
            check(true, "system(\"ls\");", allowed),
            TrustDecision::Allowed
        );
        assert_eq!(
            check(false, "system(\"ls\");", allowed),
            TrustDecision::Allowed
        );
        assert_eq!(
            check(false, "diff(sin(x), x);", blocked),
            TrustDecision::Allowed
        );
    }

    #[test]
    fn detects_system_call() {
        let calls = detect_dangerous_calls("system(\"ls\")", None);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function_name, "system");
        assert_eq!(calls[0].description, "executes shell commands");
    }

    #[test]
    fn detects_writefile() {
        let calls = detect_dangerous_calls("writefile(\"out.txt\")", None);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function_name, "writefile");
    }

    #[test]
    fn detects_batch() {
        let calls = detect_dangerous_calls("batch(\"evil.mac\")", None);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function_name, "batch");
    }

    #[test]
    fn does_not_flag_safe_functions() {
        let calls = detect_dangerous_calls("integrate(x^2, x)", None);
        assert!(calls.is_empty());
    }

    #[test]
    fn does_not_flag_diff() {
        let calls = detect_dangerous_calls("diff(sin(x), x)", None);
        assert!(calls.is_empty());
    }

    #[test]
    fn does_not_flag_substring_match() {
        // "ecosystem" contains "system" but should not be flagged
        let calls = detect_dangerous_calls("ecosystem(x)", None);
        assert!(calls.is_empty());
    }

    #[test]
    fn load_known_package_is_safe() {
        let packages = PackageCatalog::load();
        let calls = detect_dangerous_calls("load(\"distrib\")", Some(&packages));
        assert!(calls.is_empty());
    }

    #[test]
    fn load_share_packages_written_in_lisp_is_safe() {
        let packages = PackageCatalog::load();
        for input in [
            "load(\"orthopoly\")$",
            "load(\"draw\")$",
            "load(\"ctensor\")$",
        ] {
            assert!(
                detect_dangerous_calls(input, Some(&packages)).is_empty(),
                "{input}"
            );
        }
    }

    #[test]
    fn load_share_file_by_path_or_with_extension_is_dangerous() {
        let packages = PackageCatalog::load();
        for input in ["load(\"../orthopoly\")$", "load(\"orthopoly.lisp\")$"] {
            let calls = detect_dangerous_calls(input, Some(&packages));
            assert_eq!(calls.len(), 1, "{input}");
            assert_eq!(calls[0].function_name, "load");
        }
    }

    #[test]
    fn untrusted_notebook_runs_share_package_loads() {
        assert_eq!(
            check(
                false,
                "load(\"orthopoly\")$ load(\"distrib\")$",
                TrustMode::Interactive
            ),
            TrustDecision::Allowed
        );
    }

    #[test]
    fn load_unknown_file_is_dangerous() {
        let packages = PackageCatalog::load();
        let calls = detect_dangerous_calls("load(\"/tmp/evil.mac\")", Some(&packages));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function_name, "load");
    }

    #[test]
    fn load_without_packages_catalog_is_dangerous() {
        let calls = detect_dangerous_calls("load(\"distrib\")", None);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function_name, "load");
    }

    #[test]
    fn multiple_dangerous_calls() {
        let calls = detect_dangerous_calls("system(\"ls\"); writefile(\"out\")", None);
        assert_eq!(calls.len(), 2);
        let names: Vec<&str> = calls.iter().map(|c| c.function_name.as_str()).collect();
        assert!(names.contains(&"system"));
        assert!(names.contains(&"writefile"));
    }

    #[test]
    fn deduplicates_same_function() {
        let calls = detect_dangerous_calls("system(\"ls\"); system(\"pwd\")", None);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function_name, "system");
    }

    #[test]
    fn handles_whitespace_before_paren() {
        let calls = detect_dangerous_calls("system  (\"ls\")", None);
        assert_eq!(calls.len(), 1);
    }

    /// A Maxima user directory with one mxpm package, `numerics`, which
    /// ships a `numerics-optimize.mac` companion, plus a plain folder and a
    /// stray file that mxpm did not install.
    fn userdir_with_mxpm_package() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path().join("numerics");
        std::fs::create_dir(&pkg).unwrap();
        std::fs::write(pkg.join(".mxpm.json"), "{}").unwrap();
        std::fs::write(pkg.join("numerics.mac"), "").unwrap();
        std::fs::write(pkg.join("numerics-optimize.mac"), "").unwrap();
        let other = dir.path().join("scratch");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("helpers.mac"), "").unwrap();
        std::fs::write(dir.path().join("stray.mac"), "").unwrap();
        dir
    }

    fn load_is_dangerous(input: &str, userdir: &Path) -> bool {
        check_load_calls(input, Some(&PackageCatalog::load()), Some(userdir))
    }

    #[test]
    fn load_mxpm_package_is_safe() {
        let dir = userdir_with_mxpm_package();
        assert!(!load_is_dangerous("load(\"numerics\")$", dir.path()));
    }

    #[test]
    fn load_file_shipped_in_mxpm_package_is_safe() {
        let dir = userdir_with_mxpm_package();
        assert!(!load_is_dangerous(
            "load(\"numerics-optimize\")$",
            dir.path()
        ));
    }

    #[test]
    fn load_mxpm_and_catalog_packages_together_is_safe() {
        let dir = userdir_with_mxpm_package();
        assert!(!load_is_dangerous(
            "load(\"numerics\")$ load(\"distrib\")$",
            dir.path()
        ));
    }

    #[test]
    fn load_from_folder_without_mxpm_metadata_is_dangerous() {
        let dir = userdir_with_mxpm_package();
        assert!(load_is_dangerous("load(\"scratch\")$", dir.path()));
        assert!(load_is_dangerous("load(\"helpers\")$", dir.path()));
        assert!(load_is_dangerous("load(\"stray\")$", dir.path()));
    }

    #[test]
    fn load_path_into_mxpm_package_is_dangerous() {
        let dir = userdir_with_mxpm_package();
        assert!(load_is_dangerous(
            "load(\"numerics/numerics\")$",
            dir.path()
        ));
        assert!(load_is_dangerous("load(\"../numerics\")$", dir.path()));
        assert!(load_is_dangerous("load(\"numerics.mac\")$", dir.path()));
        assert!(load_is_dangerous("load(\"\")$", dir.path()));
    }

    #[test]
    fn mxpm_package_does_not_excuse_other_dangerous_calls() {
        let dir = userdir_with_mxpm_package();
        assert!(load_is_dangerous(
            "load(\"numerics\")$ load(\"/tmp/evil.mac\")$",
            dir.path()
        ));
    }

    #[test]
    fn missing_userdir_falls_back_to_catalog() {
        let missing = Path::new("/nonexistent/maxima-userdir");
        assert!(load_is_dangerous("load(\"numerics\")$", missing));
        assert!(!load_is_dangerous("load(\"distrib\")$", missing));
    }

    fn quote(input: &str) -> String {
        quote_package_loads(input, &PackageCatalog::load())
    }

    #[test]
    fn bare_package_name_is_quoted() {
        assert_eq!(quote("load(linearalgebra)$"), "load(\"linearalgebra\")$");
        assert_eq!(quote("load (distrib);"), "load (\"distrib\");");
        assert_eq!(
            quote("load( orthopoly )$ load(draw)$"),
            "load( \"orthopoly\" )$ load(\"draw\")$"
        );
        assert_eq!(
            quote("load(\n  linearalgebra\n)$"),
            "load(\n  \"linearalgebra\"\n)$"
        );
    }

    #[test]
    fn quoted_load_is_unchanged() {
        let input = "load(\"linearalgebra\")$ jacobian([x*y],[x,y]);";
        assert_eq!(quote(input), input);
    }

    #[test]
    fn other_load_arguments_are_unchanged() {
        for input in [
            "load(no_such_package)$",
            "load(f(x))$",
            "load(linearalgebra, x)$",
            "load(linearalgebra + 1)$",
            "load(2d)$",
            "load()$",
            "load(%linearalgebra)$",
            "load(linearalgebra",
        ] {
            assert_eq!(quote(input), input);
        }
    }

    #[test]
    fn longer_names_and_lisp_calls_are_unchanged() {
        for input in [
            "upload(linearalgebra)$",
            "load_pathname(linearalgebra)$",
            "%load(linearalgebra)$",
            "?load(linearalgebra)$",
            "\\load(linearalgebra)$",
            "αload(linearalgebra)$",
        ] {
            assert_eq!(quote(input), input);
        }
    }

    #[test]
    fn strings_and_comments_are_unchanged() {
        let input = "s: \"load(linearalgebra)\"$ /* load(linearalgebra) */ load(distrib)$";
        assert_eq!(
            quote(input),
            "s: \"load(linearalgebra)\"$ /* load(linearalgebra) */ load(\"distrib\")$"
        );
        // A comment between the name and its parenthesis stops the rewrite
        let input = "load(/* the package */ linearalgebra)$";
        assert_eq!(quote(input), input);
    }

    #[test]
    fn mxpm_package_name_is_quoted() {
        let dir = userdir_with_mxpm_package();
        let quoted = quote_package_loads_in(
            "load(numerics)$ load(scratch)$",
            Some(&PackageCatalog::load()),
            Some(dir.path()),
        );
        assert_eq!(quoted, "load(\"numerics\")$ load(scratch)$");
    }

    #[test]
    fn trust_check_accepts_a_bare_package_name() {
        let blocked = TrustMode::Headless {
            allow_dangerous: false,
        };
        assert_eq!(
            check(
                false,
                "load(linearalgebra)$ jacobian([x*y],[x,y]);",
                blocked
            ),
            TrustDecision::Allowed
        );
        // The symbol's value doesn't matter: the quoted name runs
        assert_eq!(
            check(
                false,
                "linearalgebra: \"/tmp/evil.mac\"$ load(linearalgebra)$",
                blocked
            ),
            TrustDecision::Allowed
        );
        assert_eq!(
            check(false, "load(no_such_package)$", blocked),
            needs(&["load"])
        );
        assert_eq!(
            check(false, "load(linearalgebra)$ load(my_helpers)$", blocked),
            needs(&["load"])
        );
    }

    #[test]
    fn blocked_message_names_the_calls_and_the_remedy() {
        let message = blocked_message(&["system".to_string()], "Trust the notebook.");
        assert_eq!(
            message,
            "Blocked dangerous call: system (executes shell commands). Trust the notebook."
        );
    }

    #[test]
    fn blocked_load_suggests_quoting_a_package_name() {
        let functions = vec!["system".to_string(), "load".to_string()];
        let message = blocked_message(&functions, "This server doesn't allow dangerous calls.");
        assert!(
            message.starts_with(
                "Blocked dangerous calls: system (executes shell commands), \
                 load (loads a file that is not a known package). \
                 This server doesn't allow dangerous calls."
            ),
            "{message}"
        );
        assert!(
            message.ends_with("as in load(\"linearalgebra\")."),
            "{message}"
        );
    }

    #[test]
    fn load_with_variable_arg_is_dangerous() {
        let packages = PackageCatalog::load();
        let calls = detect_dangerous_calls("load(filename)", Some(&packages));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function_name, "load");
    }
}
