//! Font-family list type used by the config (`ui.font_family`, `editor.font_family`, ...).
//!
//! GPUI: copy of `floem::text::FamilyOwned` and its CSS-like list parser (floem
//! `renderer/src/text/attrs.rs`, MIT, see lapce-editor-core/LICENSE-MIT) so font settings parse
//! exactly as in the Floem build. Phase 5 extends this module with the text-layout shim from
//! spike S2.

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum FamilyOwned {
    Name(String),
    Serif,
    SansSerif,
    Cursive,
    Fantasy,
    Monospace,
}

impl FamilyOwned {
    /// Concrete family for GPUI (it has no generic families). Same table as Floem's
    /// cosmic-text setup (`renderer/src/text/layout.rs`: sans-serif per OS) except `monospace`,
    /// which maps to a system font with real bold/italic faces (gap G33, spike S7).
    pub fn resolve(&self) -> String {
        match self {
            FamilyOwned::Name(n) => n.clone(),
            FamilyOwned::SansSerif => if cfg!(target_os = "macos") {
                "Helvetica Neue"
            } else if cfg!(target_os = "windows") {
                "Segoe UI"
            } else {
                "Noto Sans"
            }
            .into(),
            FamilyOwned::Monospace => if cfg!(target_os = "macos") {
                "Menlo"
            } else if cfg!(target_os = "windows") {
                "Consolas"
            } else {
                "DejaVu Sans Mono"
            }
            .into(),
            FamilyOwned::Serif => "Times New Roman".into(),
            FamilyOwned::Cursive => "Comic Sans MS".into(),
            FamilyOwned::Fantasy => "Impact".into(),
        }
    }

    pub fn parse_list(s: &str) -> impl Iterator<Item = FamilyOwned> + '_ + Clone {
        ParseList {
            source: s.as_bytes(),
            len: s.len(),
            pos: 0,
        }
    }
}

#[derive(Clone)]
struct ParseList<'a> {
    source: &'a [u8],
    len: usize,
    pos: usize,
}

impl Iterator for ParseList<'_> {
    type Item = FamilyOwned;

    fn next(&mut self) -> Option<Self::Item> {
        let mut quote = None;
        let mut pos = self.pos;
        while pos < self.len && {
            let ch = self.source[pos];
            ch.is_ascii_whitespace() || ch == b','
        } {
            pos += 1;
        }
        self.pos = pos;
        if pos >= self.len {
            return None;
        }
        let first = self.source[pos];
        let mut start = pos;
        if let b'"' | b'\'' = first {
            quote = Some(first);
            pos += 1;
            start += 1;
        }
        if let Some(quote) = quote {
            while pos < self.len {
                if self.source[pos] == quote {
                    self.pos = pos + 1;
                    return Some(FamilyOwned::Name(
                        core::str::from_utf8(self.source.get(start..pos)?)
                            .ok()?
                            .trim()
                            .to_string(),
                    ));
                }
                pos += 1;
            }
            self.pos = pos;
            return Some(FamilyOwned::Name(
                core::str::from_utf8(self.source.get(start..pos)?)
                    .ok()?
                    .trim()
                    .to_string(),
            ));
        }
        let mut end = start;
        while pos < self.len {
            if self.source[pos] == b',' {
                pos += 1;
                break;
            }
            pos += 1;
            end += 1;
        }
        self.pos = pos;
        let name = core::str::from_utf8(self.source.get(start..end)?)
            .ok()?
            .trim();
        Some(match name.to_lowercase().as_str() {
            "serif" => FamilyOwned::Serif,
            "sans-serif" => FamilyOwned::SansSerif,
            "monospace" => FamilyOwned::Monospace,
            "cursive" => FamilyOwned::Cursive,
            "fantasy" => FamilyOwned::Fantasy,
            _ => FamilyOwned::Name(name.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::FamilyOwned::{self, *};

    #[test]
    fn parses_like_floem() {
        let v: Vec<FamilyOwned> =
            FamilyOwned::parse_list(r#""JetBrains Mono", Fira Code, monospace"#)
                .collect();
        assert_eq!(
            v,
            vec![
                Name("JetBrains Mono".into()),
                Name("Fira Code".into()),
                Monospace
            ]
        );
        assert_eq!(FamilyOwned::parse_list("").count(), 0);
    }
}
