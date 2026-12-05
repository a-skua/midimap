//! Japanese (CJK) glyphs: egui's bundled fonts only cover Latin/Cyrillic,
//! so load a system font as a fallback.

use std::path::PathBuf;

use eframe::egui::{
    self, FontData, FontFamily,
    epaint::text::{FontInsert, FontPriority, InsertFontFamily},
};

/// Overrides the search below: a .ttf/.otf/.ttc file (face 0 is used).
const FONT_ENV: &str = "MIDIMAP_GUI_FONT";

const CANDIDATES: &[&str] = &[
    // macOS
    "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    // Debian / Ubuntu (fonts-noto-cjk)
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    // Arch (noto-fonts-cjk)
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    // Fedora (google-noto-sans-cjk-fonts)
    "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    // Debian / Ubuntu (fonts-ipafont-gothic, fonts-takao-gothic)
    "/usr/share/fonts/opentype/ipafont-gothic/ipagp.ttf",
    "/usr/share/fonts/truetype/takao-gothic/TakaoPGothic.ttf",
];

/// Add the first CJK font found as a fallback. Returns the path used,
/// or `None` if none was found (Japanese text then shows as boxes).
pub fn install_cjk_fallback(ctx: &egui::Context) -> Option<PathBuf> {
    let env = std::env::var_os(FONT_ENV).map(PathBuf::from);
    let path = env
        .into_iter()
        .chain(CANDIDATES.iter().map(PathBuf::from))
        .find(|p| p.is_file())?;
    let bytes = std::fs::read(&path).ok()?;

    ctx.add_font(FontInsert::new(
        "cjk-fallback",
        FontData::from_owned(bytes),
        vec![
            InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Lowest,
            },
            InsertFontFamily {
                family: FontFamily::Monospace,
                priority: FontPriority::Lowest,
            },
        ],
    ));
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_japanese(ctx: &egui::Context) -> bool {
        // Fonts are (re)built at the start of a pass.
        let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        ctx.fonts_mut(|f| {
            f.has_glyphs(
                &egui::FontId::proportional(14.0),
                "日本語のテキスト、カタカナ",
            )
        })
    }

    #[test]
    fn default_fonts_lack_japanese() {
        assert!(!has_japanese(&egui::Context::default()));
    }

    /// Only meaningful where one of the candidate fonts is installed.
    #[test]
    fn fallback_renders_japanese_when_found() {
        let ctx = egui::Context::default();
        match install_cjk_fallback(&ctx) {
            Some(path) => assert!(has_japanese(&ctx), "no glyphs from {}", path.display()),
            None => eprintln!("no CJK font installed; skipping"),
        }
    }
}
