//! # codegraph-parsers-tier3
//!
//! Extra languages, opt-in behind the `extra-languages` feature: COBOL, Fortran,
//! Dart, Zig, R and Perl. They reuse the broad Tier 2 extractor and add only the
//! grammar wiring and language-specific shapes that differ.
//!
//! Behaviour reference: CodeGraph's `extra-languages` set. Kite keeps them out of
//! the default build because the grammars are heavy.

use codegraph_parser::Parser;
use codegraph_parsers_tier2::Tier2Parser;

/// All Tier 3 parsers.
pub fn parsers() -> Vec<Box<dyn Parser>> {
    vec![
        Box::new(Tier2Parser::new("cobol", &["cob", "cbl", "cobol"], || {
            arborium_cobol::language().into()
        })),
        Box::new(Tier2Parser::new(
            "fortran",
            &["f", "f90", "f95", "f03"],
            fortran,
        )),
        Box::new(Tier2Parser::new("dart", &["dart"], dart)),
        Box::new(Tier2Parser::new("zig", &["zig"], zig)),
        Box::new(Tier2Parser::new("r", &["r"], r)),
        Box::new(Tier2Parser::new("perl", &["pl", "pm"], perl)),
    ]
}

fn fortran() -> tree_sitter::Language {
    tree_sitter_fortran::LANGUAGE.into()
}
fn dart() -> tree_sitter::Language {
    tree_sitter_dart::LANGUAGE.into()
}
fn zig() -> tree_sitter::Language {
    tree_sitter_zig::LANGUAGE.into()
}
fn r() -> tree_sitter::Language {
    tree_sitter_r::LANGUAGE.into()
}
fn perl() -> tree_sitter::Language {
    ts_parser_perl::LANGUAGE.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    struct Case {
        language: &'static str,
        extension: &'static str,
        source: &'static str,
    }

    fn cases() -> Vec<Case> {
        vec![
            Case {
                language: "cobol",
                extension: "cob",
                source: "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. HELLO.\n       PROCEDURE DIVISION.\n       MAIN-PARAGRAPH.\n           DISPLAY \"HI\".\n           STOP RUN.\n",
            },
            Case {
                language: "fortran",
                extension: "f90",
                source: "module user\ncontains\nsubroutine save(x)\ninteger :: x\nend subroutine\nend module\n",
            },
            Case {
                language: "dart",
                extension: "dart",
                source: "class User { void save() { db.write(); } }\n",
            },
            Case {
                language: "zig",
                extension: "zig",
                source: "pub fn save(x: i32) i32 { return x; }\n",
            },
            Case {
                language: "r",
                extension: "r",
                source: "save <- function(x) { x }\n",
            },
            Case {
                language: "perl",
                extension: "pl",
                source: "sub save { my $x = shift; return $x; }\n",
            },
        ]
    }

    #[test]
    fn every_tier3_language_parses_and_finds_something() {
        let parsers = parsers();
        for case in cases() {
            let parser = parsers
                .iter()
                .find(|p| p.language() == case.language)
                .unwrap_or_else(|| panic!("missing parser {}", case.language));
            let parsed = parser
                .parse(Path::new(case.extension), case.source)
                .unwrap_or_else(|e| panic!("{} parse: {}", case.language, e.message));
            assert!(
                !parsed.entities.is_empty()
                    || !parsed.imports.is_empty()
                    || !parsed.calls.is_empty(),
                "{} found nothing in its sample",
                case.language
            );
        }
    }

    #[test]
    fn malformed_input_does_not_panic() {
        for parser in parsers() {
            let _ = parser.parse(Path::new("broken"), "!!! ??? {{{ ]]]");
        }
    }
}
