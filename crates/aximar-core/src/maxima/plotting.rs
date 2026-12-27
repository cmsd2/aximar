use std::sync::OnceLock;

/// Embedded Lisp helpers for the plotting functions (loaded first).
///
/// Defines `ax__mktemp` plus the optional ndarray-support helpers
/// (`$ax__ndarray_p`, `$ax__ndarray_to_list`, `$ax__ndarray_to_matrix`).
/// Without the ndarray helpers, `ax__maybe_matrix` in `ax_plotting.mac`
/// returns an unsimplified `if` form when matrix-like input flows
/// through ax_heatmap / ax_bar / etc., which then crashes
/// `ax__float_matrix_to_json`.
const AX_PLOTTING_LISP: &str = include_str!("ax_plotting.lisp");

/// Embedded Maxima code defining ax_plot2d, ax_draw2d, ax_draw3d plotting functions.
///
/// These functions produce Plotly.js JSON specs written to temp files, which the
/// parser detects and reads (same pattern as gnuplot SVG files).
const AX_PLOTTING_MAC: &str = include_str!("ax_plotting.mac");

/// Returns the raw Lisp helper source (for integration tests that write to a file).
pub fn plotting_lisp_code() -> &'static str {
    AX_PLOTTING_LISP
}

/// Returns the Lisp helper bundle as a single `:lisp` line
/// suitable for sending through Maxima stdin during session init.
///
/// Built once from `AX_PLOTTING_LISP` by stripping `;` line comments
/// and collapsing onto one physical line, since Maxima's `:lisp`
/// directive reads one form per line.  The progn wrapper keeps every
/// top-level form (defvars, defuns, in-package) inside a single form
/// so we can ship them in one go without the per-form acknowledgement
/// dance.
pub fn plotting_lisp_stdin() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED.get_or_init(|| lisp_stdin_line(AX_PLOTTING_LISP))
}

/// What [`lisp_stdin_line`] puts around the source.
///
/// SBCL warns about a function that calls one defined later in the same
/// form, and prints the whole form with the warning: 68 kB for ax-plots
/// 0.4.0.  Session setup writes all its input before it reads, so output
/// that fills the pipe stops Maxima reading, and both wait for ever.
/// `eval` compiles while the handler is in place.  Errors still print.
const LISP_LINE_START: &str =
    ":lisp (handler-bind ((warning (function muffle-warning))) (eval '(progn ";
const LISP_LINE_END: &str = ")))\n";

/// Lisp source as a single `:lisp` line that evaluates it: `;` line comments
/// stripped and the rest joined with spaces, since Maxima's `:lisp`
/// directive reads one form per line.
///
/// A `;` in a string, in a `|symbol|` or after a backslash (`#\;`) is kept:
/// cutting a docstring there leaves the string open, and then nothing in
/// the source is defined.  A line break in a string becomes a space.
/// `#| |#` comments aren't handled.
pub(crate) fn lisp_stdin_line(source: &str) -> String {
    let mut line = String::from(LISP_LINE_START);
    // The delimiter that ends the string or |symbol| we are in
    let mut inside: Option<char> = None;
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                line.push(c);
                line.extend(chars.next().map(|e| if e == '\n' { ' ' } else { e }));
            }
            '\r' => {}
            '\n' => line.push(' '),
            '"' | '|' if inside.is_none() => {
                line.push(c);
                inside = Some(c);
            }
            ';' if inside.is_none() => {
                chars.by_ref().find(|&d| d == '\n');
                line.push(' ');
            }
            _ => {
                line.push(c);
                if inside == Some(c) {
                    inside = None;
                }
            }
        }
    }
    line.push_str(LISP_LINE_END);
    line
}

/// Returns the Maxima code to be evaluated during session init.
pub fn plotting_init_code() -> &'static str {
    AX_PLOTTING_MAC
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source as `lisp_stdin_line` sends it, without what goes around it
    fn flat(source: &str) -> String {
        lisp_stdin_line(source)
            .strip_prefix(LISP_LINE_START)
            .and_then(|l| l.strip_suffix(LISP_LINE_END))
            .unwrap()
            .to_string()
    }

    #[test]
    fn comments_go_and_forms_join() {
        assert_eq!(
            flat(";;; top\n(defvar a 1) ; one\n(defvar b 2)"),
            " (defvar a 1)  (defvar b 2)"
        );
    }

    #[test]
    fn a_semicolon_that_is_not_a_comment_stays() {
        for source in [
            r#"(defun f () "yes; no" 1)"#,
            r#"(defun f () "a \"quoted\"; b" 1)"#,
            r"(char= c #\;)",
            r#"(list #\" #\;)"#,
            "(quote |a;b|)",
        ] {
            assert_eq!(flat(source), source);
        }
    }

    #[test]
    fn a_string_can_span_lines() {
        assert_eq!(
            flat("(defun f ()\r\n  \"one;\r\n   two\" 1)"),
            "(defun f ()   \"one;    two\" 1)"
        );
    }

    /// Parentheses outside strings and character literals: how deep they are
    /// left open, and how many top-level forms there are.
    fn depth_and_forms(lisp: &str) -> (i32, usize) {
        let (mut depth, mut forms, mut in_string) = (0, 0, false);
        let mut chars = lisp.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '"' => in_string = !in_string,
                '(' if !in_string => {
                    forms += usize::from(depth == 0);
                    depth += 1;
                }
                ')' if !in_string => depth -= 1,
                _ => {}
            }
        }
        assert!(!in_string, "a string is left open");
        (depth, forms)
    }

    /// Every top-level form of ax_plotting.lisp reaches Maxima.  Each starts
    /// in the first column of the file, so they can be counted there.
    #[test]
    fn the_plotting_helpers_survive_as_one_line() {
        let source_forms = AX_PLOTTING_LISP
            .lines()
            .filter(|l| l.starts_with('('))
            .count();
        assert_eq!(depth_and_forms(&flat(AX_PLOTTING_LISP)), (0, source_forms));
        assert_eq!(plotting_lisp_stdin().matches('\n').count(), 1);
    }
}
