//! The `instructions` text each server sends when a client connects.
//!
//! Clients that defer tool loading show the model these instructions and
//! nothing else from the server until it searches for a tool. So they lead
//! with when to use Maxima. How to use each tool lives in that tool's
//! description, which the model reads once it has picked the tool.

/// When to reach for Maxima. Both servers open with it.
const WHEN_TO_USE: &str = "Aximar runs the Maxima computer algebra system. Use it whenever \
an answer depends on an exact symbolic or numeric computation: integrals, derivatives, \
limits, series, solving equations or ODEs, simplification, matrix algebra, exact arithmetic \
on large numbers. Call it before answering, without waiting for the user to ask. If you \
work a result out by hand, check it in Maxima before presenting it (differentiate an \
antiderivative, substitute a solution back). Skip it for arithmetic you can do exactly at \
a glance.";

/// How to turn Maxima's answer into the one the user sees.
const PRESENTING: &str = "Maxima's form of a result is not always the clearest. It may \
return `gamma_incomplete` or `expintegral_e` where a standard function (Ci, Si, erf) reads \
better. Present the clearer form, and confirm in Maxima that it equals Maxima's answer. \
When presenting a result in chat, write the LaTeX yourself. The `latex` field holds \
Maxima's TeX for the final value only.";

/// Simplifying, and testing two expressions for equality.
const SIMPLIFYING: &str = "To simplify an expression, or to show two are equal by reducing \
their difference `d` to 0, work up this ladder and stop at the first step that settles it. \
(1) Cheap routines: `ratsimp(trigreduce(d))` and `ratsimp(exponentialize(d))` settle most \
trig identities where `trigsimp` stops short. To simplify, apply `ratsimp`, `trigsimp`, \
`trigreduce`, `factor` and `radcan`, and keep the smallest result. (2) If a difference \
comes back as anything other than `0`, it is a residue, even when you can see that it \
cancels. Call fullsimp next instead of trying more variants of step 1. \
`file_search(\"fullsimp\")` returns its path, or `false` when it is not installed. Then \
`load(\"fullsimp\")$ fullsimp(d);` searches Maxima's simplifiers for the smallest form and \
discards any form that disagrees with its input numerically. Use it the same way when a \
simplified form still looks reducible. (3) If fullsimp is missing or also leaves a residue, \
compare numerically at a few real and complex points. In the answer, say what Maxima \
returned. Write that Maxima reduced a difference to 0 only when its output was `0`. If you \
read the cancellation off a residue yourself, or checked numerically, say so. `radcan` and \
`logcontract` can pick the wrong branch, so check what they return numerically.";

const GREEK_NOTEBOOK: &str = "Prefer Unicode Greek letters (α, β, γ, δ, θ, λ, μ, π, σ, φ, \
ω, etc.) in Maxima code, markdown cells and comments, and when presenting results. Write π \
rather than %pi, ∞ rather than inf. Aximar translates them to Maxima symbols. Notation that \
isn't Maxima syntax, such as ∑, ∫, ∂, ≈, ° or 2π, is rejected with a hint: write sum(...), \
integrate(...), diff(...), 2*π.";

const GREEK_SESSION: &str = "Prefer Unicode Greek letters (α, β, γ, δ, θ, λ, μ, π, σ, φ, \
ω, etc.) in Maxima code. Write π rather than %pi, ∞ rather than inf. Aximar translates them \
to Maxima symbols. Notation that isn't Maxima syntax, such as ∑, ∫, ∂, ≈, ° or 2π, is \
rejected with a hint: write sum(...), integrate(...), diff(...), 2*π.";

/// Maxima pitfalls that break single evaluations as well as notebooks.
const PITFALLS: &str = "Two Maxima pitfalls. The comma is not a statement separator: \
`a, b` means `ev(a, b)`, so `print(\"hello\"), print(x)` fails. Use separate statements \
(`print(\"hello\")$ print(x);`), a `block()`, or one `print(\"hello\", x)`. And Maxima \
keeps expressions with symbolic constants symbolic: `cos(2*%pi*0.73)` stays \
`cos(1.46*%pi)`. Wrap them in `float()` when you need a number, especially when building \
long numeric lists.";

const PACKAGES: &str = "Many functions live in loadable packages (e.g. `distrib`, \
`linearalgebra`). Find them with `search_packages`, see what one provides with `get_package`, \
and load it with `load(\"name\")$` before use.";

const NOTEBOOK_TOOLS: &str = "For a one-off computation use `evaluate_expression`. Build a \
notebook only when the user asks for one, or when the work spans steps they will want to \
re-run. Most tools take an optional `notebook_id`; without it they act on the active \
notebook.";

const SESSION_TOOLS: &str = "Use `evaluate_expression` to run Maxima code. Session state \
persists between calls: variables, function definitions and loaded packages carry over. \
Use `restart_session` to start fresh. To rebuild a notebook's state from its cells in one \
call, use `evaluate_cells`, which runs them in a fresh session of their own. Pass \
`session_id` to target a session made with `create_session`; without it, tools act on the \
default session.";

/// Instructions for the notebook server (`--notebook` and connected mode).
pub(crate) fn notebook() -> String {
    [
        WHEN_TO_USE,
        NOTEBOOK_TOOLS,
        PRESENTING,
        SIMPLIFYING,
        GREEK_NOTEBOOK,
        PITFALLS,
        PACKAGES,
    ]
    .join("\n\n")
}

/// Instructions for the session server (simple mode).
pub(crate) fn session() -> String {
    [
        WHEN_TO_USE,
        SESSION_TOOLS,
        PRESENTING,
        SIMPLIFYING,
        GREEK_SESSION,
        PITFALLS,
        PACKAGES,
    ]
    .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_servers_open_with_when_to_use() {
        assert!(notebook().starts_with(WHEN_TO_USE));
        assert!(session().starts_with(WHEN_TO_USE));
    }

    #[test]
    fn line_continuations_leave_single_spaces() {
        for text in [notebook(), session()] {
            assert!(!text.contains("  "), "double space in: {text}");
        }
    }
}
