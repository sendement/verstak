//! The system's sans and monospace fonts, egui's own after them.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

#[cfg(target_os = "linux")]
fn system(pattern: &str) -> Option<FontData> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}\t%{index}", pattern]).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let (path, index) = text.split_once('\t')?;
    let low = path.to_lowercase();
    if ![".ttf", ".otf", ".ttc", ".otc"].iter().any(|e| low.ends_with(e)) {
        return None;
    }
    let mut f = FontData::from_owned(std::fs::read(path).ok()?);
    // (The high half of fontconfig's index is a variable font's instance.)
    f.index = index.trim().parse::<u32>().unwrap_or(0) & 0xffff;
    Some(f)
}

/// (No fontconfig there: the fonts of the system's folders.)
#[cfg(not(target_os = "linux"))]
fn system(pattern: &str) -> Option<FontData> {
    use fontdb::{Database, Family, Query, Weight};
    static DB: std::sync::OnceLock<Database> = std::sync::OnceLock::new();
    let db = DB.get_or_init(|| {
        let mut db = Database::new();
        db.load_system_fonts();
        let (sans, mono) = if cfg!(windows) { ("Segoe UI", "Consolas") } else { ("Helvetica Neue", "Menlo") };
        db.set_sans_serif_family(sans);
        db.set_monospace_family(mono);
        db
    });
    let family = if pattern.starts_with("monospace") { Family::Monospace } else { Family::SansSerif };
    let weight = if pattern.ends_with(":bold") { Weight::BOLD } else { Weight::NORMAL };
    let id = db.query(&Query { families: &[family], weight, ..Query::default() })?;
    db.with_face_data(id, |data, index| {
        let mut f = FontData::from_owned(data.to_vec());
        f.index = index;
        f
    })
}

pub fn set(ctx: &egui::Context) {
    let mut d = FontDefinitions::default();
    for (name, fam) in [("sans-serif", FontFamily::Proportional), ("monospace", FontFamily::Monospace)] {
        if let Some(f) = system(name) {
            d.font_data.insert(name.into(), Arc::new(f));
            d.families.entry(fam).or_default().insert(0, name.into());
        }
    }
    // (Bold, for Markdown; of a variable font its weight is set.)
    let mut bold = d.families[&FontFamily::Proportional].clone();
    if let Some(mut f) = system("sans-serif:bold") {
        f.tweak.coords = egui::epaint::text::VariationCoords::new([(*b"wght", 700.0)]);
        d.font_data.insert("bold".into(), Arc::new(f));
        bold.insert(0, "bold".into());
    }
    d.families.insert(FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(d);
}
