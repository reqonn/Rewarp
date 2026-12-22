//! Font setup shared by every window: Segoe UI (regular + semibold),
//! Segoe UI Symbol as a fallback, and Phosphor Fill icons.

use egui::{FontData, FontDefinitions, FontFamily, FontTweak};

use super::theme::SEMIBOLD;

/// How much, as a share of the size, so that text beside an icon or in a button
/// is in the middle.
const RAISED: f32 = 0.064;

const REGULAR: &str = "segoe_ui";
const SEMIBOLD_DATA: &str = "segoe_ui_semibold";
const SYMBOLS: &str = "segoe_sym";
const ICONS: &str = "phosphor_fill";
const ICONS_BOLD: &str = "phosphor_bold";

/// Builds the font set. Call once at startup and pass to `ctx.set_fonts`.
pub fn definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    install(&mut fonts);
    fonts
}

/// Adds Rewarp's fonts to `fonts`. Missing system fonts are skipped, in which
/// case egui's bundled font is used, so this never fails.
pub fn install(fonts: &mut FontDefinitions) {
    let regular = load_system_font(fonts, REGULAR, "segoeui.ttf");
    let semibold = load_system_font(fonts, SEMIBOLD_DATA, "seguisb.ttf");
    let symbols = load_system_font(fonts, SYMBOLS, "seguisym.ttf");
    fonts.font_data.insert(
        ICONS.to_owned(),
        egui_phosphor::Variant::Fill.font_data(),
    );
    fonts
        .font_data
        .insert(ICONS_BOLD.to_owned(), egui_phosphor::Variant::Bold.font_data());
    fonts.families.insert(
        FontFamily::Name(super::icons::BOLD_FAMILY.into()),
        vec![ICONS_BOLD.to_owned()],
    );

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    if regular {
        proportional.insert(0, REGULAR.to_owned());
    }
    // Icons and symbols are fallbacks after the text font, so glyphs from the
    // icon font's private-use area resolve while normal text stays Segoe.
    proportional.insert(usize::from(regular), ICONS.to_owned());
    if symbols {
        proportional.push(SYMBOLS.to_owned());
    }
    let fallback = proportional.clone();

    let mut semibold_chain = Vec::with_capacity(fallback.len() + 1);
    if semibold {
        semibold_chain.push(SEMIBOLD_DATA.to_owned());
    }
    semibold_chain.extend(fallback);
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), semibold_chain);
}

fn load_system_font(fonts: &mut FontDefinitions, key: &str, file: &str) -> bool {
    let Some(dir) = std::env::var_os("WINDIR") else {
        return false;
    };
    let path = std::path::Path::new(&dir).join("Fonts").join(file);
    match std::fs::read(path) {
        Ok(mut bytes) => {
            // Bold letters fill more of their space.
            loosen(&mut bytes, if key == SEMIBOLD_DATA { 0.022 } else { 0.010 });
            // In Segoe UI the capitals lie a little below the middle of a line.
            let tweak = FontTweak { y_offset_factor: -RAISED, ..FontTweak::default() };
            fonts
                .font_data
                .insert(key.to_owned(), FontData::from_owned(bytes).tweak(tweak));
            true
        }
        Err(_) => false,
    }
}

/// Gives every letter a little more room (`share` of the font size). Letters are placed on whole pixels,
/// which at small sizes pushes some of them against each other.
fn loosen(font: &mut [u8], share: f32) -> Option<()> {
    let u16_at = |f: &[u8], at: usize| Some(u16::from_be_bytes(f.get(at..at + 2)?.try_into().ok()?));
    let table = |f: &[u8], tag: &[u8; 4]| {
        let n = usize::from(u16_at(f, 4)?);
        let entry = (0..n).map(|i| 12 + i * 16).find(|&e| f.get(e..e + 4) == Some(tag))?;
        Some(u32::from_be_bytes(f.get(entry + 8..entry + 12)?.try_into().ok()?) as usize)
    };
    let (head, hhea, hmtx) = (table(font, b"head")?, table(font, b"hhea")?, table(font, b"hmtx")?);
    let more = (f32::from(u16_at(font, head + 18)?) * share).round() as u16;
    for i in 0..usize::from(u16_at(font, hhea + 34)?) {
        let at = hmtx + i * 4;
        let wide = u16_at(font, at)?;
        // Marks that sit on other letters have no width of their own.
        if wide > 0 {
            font.get_mut(at..at + 2)?.copy_from_slice(&wide.saturating_add(more).to_be_bytes());
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semibold_family_and_icons_are_always_registered() {
        let fonts = definitions();
        assert!(fonts.font_data.contains_key(ICONS));
        let semibold = &fonts.families[&FontFamily::Name(SEMIBOLD.into())];
        assert!(semibold.iter().any(|f| f == ICONS));
        let proportional = &fonts.families[&FontFamily::Proportional];
        assert!(proportional.iter().any(|f| f == ICONS));
    }
}
