//! # codegraph-registry
//!
//! Extension-to-parser registry for Kite's code intelligence. Tier 1 is the
//! first shipping set: TypeScript/JavaScript, Python, C#, Kotlin, Java, PHP,
//! Rust and Go.
//!
//! Behaviour reference: CodeGraph's parser registry. Kite starts with explicit
//! tiers instead of a global 38-language build so the default binary stays lean.

use std::path::Path;

use codegraph_parser::Parser;
use codegraph_parsers_csharp::CSharpParser;
use codegraph_parsers_go::GoParser;
use codegraph_parsers_java::JavaParser;
use codegraph_parsers_kotlin::KotlinParser;
use codegraph_parsers_php::PhpParser;
use codegraph_parsers_python::PythonParser;
use codegraph_parsers_rust::RustParser;
use codegraph_parsers_typescript::TypeScriptParser;
use serde::Serialize;

/// One language in the parser matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageInfo {
    /// Language label.
    pub language: &'static str,
    /// File extensions without the dot.
    pub extensions: Vec<&'static str>,
    /// Tier label: `tier1`, `tier2` or `extraLanguages`.
    pub tier: &'static str,
}

/// A set of language parsers.
pub struct Registry {
    parsers: Vec<Box<dyn Parser>>,
}

impl Registry {
    /// The Tier 1 parser set.
    pub fn tier1() -> Self {
        Self {
            parsers: vec![
                Box::new(TypeScriptParser),
                Box::new(PythonParser),
                Box::new(CSharpParser),
                Box::new(KotlinParser),
                Box::new(JavaParser),
                Box::new(PhpParser),
                Box::new(RustParser),
                Box::new(GoParser),
            ],
        }
    }

    /// Tier 2 parser set. Available with the `tier2` feature.
    #[cfg(feature = "tier2")]
    pub fn tier2() -> Self {
        Self {
            parsers: codegraph_parsers_tier2::parsers(),
        }
    }

    /// Tier 3 parser set. Available with the `extra-languages` feature.
    #[cfg(feature = "extra-languages")]
    pub fn tier3() -> Self {
        Self {
            parsers: codegraph_parsers_tier3::parsers(),
        }
    }

    /// Every enabled parser. Tier 2 is included with `tier2`; Tier 3 with
    /// `extra-languages`.
    pub fn all() -> Self {
        #[allow(unused_mut)]
        let mut registry = Self::tier1();
        #[cfg(feature = "tier2")]
        registry.parsers.extend(codegraph_parsers_tier2::parsers());
        #[cfg(feature = "extra-languages")]
        registry.parsers.extend(codegraph_parsers_tier3::parsers());
        registry
    }

    /// The enabled language matrix, with tier and extensions.
    pub fn matrix() -> Vec<LanguageInfo> {
        let mut out = Vec::new();
        for parser in Self::tier1().parsers {
            out.push(info(parser.as_ref(), "tier1"));
        }
        #[cfg(feature = "tier2")]
        for parser in Self::tier2().parsers {
            out.push(info(parser.as_ref(), "tier2"));
        }
        #[cfg(feature = "extra-languages")]
        for parser in Self::tier3().parsers {
            out.push(info(parser.as_ref(), "extraLanguages"));
        }
        out
    }

    /// Parser for a file path, by extension or well-known filename.
    pub fn parser_for(&self, path: &Path) -> Option<&dyn Parser> {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.eq_ignore_ascii_case("Dockerfile") || name.eq_ignore_ascii_case("Containerfile")
            {
                return self
                    .parsers
                    .iter()
                    .find(|parser| parser.language() == "dockerfile")
                    .map(|parser| parser.as_ref());
            }
        }
        let ext = path.extension().and_then(|e| e.to_str())?;
        self.parsers
            .iter()
            .find(|parser| {
                parser
                    .extensions()
                    .iter()
                    .any(|candidate| *candidate == ext)
            })
            .map(|parser| parser.as_ref())
    }

    /// Language labels in registry order.
    pub fn languages(&self) -> Vec<&'static str> {
        self.parsers
            .iter()
            .map(|parser| parser.language())
            .collect()
    }

    /// Is this extension supported?
    pub fn supports_extension(&self, ext: &str) -> bool {
        self.parsers.iter().any(|parser| {
            parser
                .extensions()
                .iter()
                .any(|candidate| *candidate == ext)
        })
    }
}

fn info(parser: &dyn Parser, tier: &'static str) -> LanguageInfo {
    LanguageInfo {
        language: parser.language(),
        extensions: parser.extensions().to_vec(),
        tier,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier1_covers_every_shipping_language_and_extension() {
        let registry = Registry::tier1();
        let languages = registry.languages();
        for language in [
            "typescript",
            "python",
            "csharp",
            "kotlin",
            "java",
            "php",
            "rust",
            "go",
        ] {
            assert!(languages.contains(&language), "missing {language}");
        }
        for (path, language) in [
            ("a.ts", "typescript"),
            ("a.tsx", "typescript"),
            ("a.py", "python"),
            ("a.cs", "csharp"),
            ("a.kt", "kotlin"),
            ("a.java", "java"),
            ("a.php", "php"),
            ("a.rs", "rust"),
            ("a.go", "go"),
        ] {
            let parser = registry.parser_for(Path::new(path)).expect(path);
            assert_eq!(parser.language(), language);
        }
        assert!(!registry.supports_extension("rb"));
        assert!(registry.parser_for(Path::new("a.txt")).is_none());
    }

    #[cfg(all(feature = "tier2", feature = "extra-languages"))]
    #[test]
    fn matrix_has_all_38_languages() {
        let matrix = Registry::matrix();
        assert_eq!(matrix.len(), 38, "expected 38 languages");
        assert!(matrix
            .iter()
            .any(|row| row.language == "typescript" && row.tier == "tier1"));
        assert!(matrix
            .iter()
            .any(|row| row.language == "ruby" && row.tier == "tier2"));
        assert!(matrix
            .iter()
            .any(|row| row.language == "cobol" && row.tier == "extraLanguages"));
    }

    #[cfg(feature = "extra-languages")]
    #[test]
    fn all_includes_tier3_extra_languages() {
        let registry = Registry::all();
        for language in ["cobol", "fortran", "dart", "zig", "r", "perl"] {
            assert!(
                registry.languages().contains(&language),
                "missing {language}"
            );
        }
    }

    #[cfg(feature = "tier2")]
    #[test]
    fn all_includes_tier2_and_handles_dockerfile_names() {
        let registry = Registry::all();
        for language in [
            "ruby", "swift", "c", "cpp", "scala", "lua", "elixir", "haskell",
        ] {
            assert!(
                registry.languages().contains(&language),
                "missing {language}"
            );
        }
        assert_eq!(
            registry
                .parser_for(Path::new("Dockerfile"))
                .map(|p| p.language()),
            Some("dockerfile")
        );
        assert_eq!(
            registry
                .parser_for(Path::new("a.toml"))
                .map(|p| p.language()),
            Some("toml")
        );
    }
}
