//! Markdown drawn (from zapros): headings, lists, quotes, tables, code.

use egui::text::LayoutJob;
use egui::{Color32, FontId, RichText, Stroke};

use crate::t;

/// Whether `mark` at `i` opens (or, `closing`, closes) emphasis, as in
/// CommonMark: `_` inside a word (my_table_name) is just a character, and
/// nothing opens without a mark to close it further on.
fn emphasis(text: &str, i: usize, mark: &str, closing: bool) -> bool {
    let underscore = mark.starts_with('_');
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let can_close = |at: usize| {
        let before = text[..at].chars().next_back();
        let after = text[at + mark.len()..].chars().next();
        before.is_some_and(|c| !c.is_whitespace()) && !(underscore && word(after))
    };
    if closing {
        return can_close(i);
    }
    let before = text[..i].chars().next_back();
    let after = text[i + mark.len()..].chars().next();
    let can_open = after.is_some_and(|c| !c.is_whitespace()) && !(underscore && word(before));
    can_open && text[i + mark.len()..].match_indices(mark).any(|(j, _)| j > 0 && can_close(i + mark.len() + j))
}

/// **bold**, *italic* / _italic_, `code`, [text](link).
fn inline(ui: &egui::Ui, text: &str, size: f32, strong: bool, job: &mut LayoutJob) {
    let base = ui.visuals().text_color();
    let strong_c = ui.visuals().strong_text_color();
    let code_bg = ui.visuals().code_bg_color;
    let link = ui.visuals().hyperlink_color;
    let mut bold = strong;
    let mut italic = false;
    let mut strike = false;
    let mut chars = text.char_indices().peekable();
    let mut run = String::new();
    let push = |job: &mut LayoutJob, s: &mut String, bold: bool, italic: bool, strike: bool| {
        if s.is_empty() {
            return;
        }
        let font = if bold { FontId::new(size, egui::FontFamily::Name("bold".into())) } else { FontId::proportional(size) };
        let c = if bold { strong_c } else { base };
        let mut f = egui::TextFormat::simple(font, c);
        f.italics = italic;
        if strike {
            f.strikethrough = Stroke::new(1.0, c);
        }
        job.append(s, 0.0, f);
        s.clear();
    };
    // Which mark opened the bold / italic now on (`**` / `__`, `*` / `_`).
    let mut bold_by: Option<&str> = None;
    let mut italic_by: Option<&str> = None;
    while let Some((i, c)) = chars.next() {
        let rest = &text[i..];
        if c == '\\' && rest[1..].starts_with(|n: char| n.is_ascii_punctuation()) {
            // \_ \* \` …: the mark itself.
            let (_, n) = chars.next().unwrap();
            run.push(n);
        } else if rest.starts_with("~~") {
            push(job, &mut run, bold, italic, strike);
            strike = !strike;
            chars.next();
        } else if let Some(mark) = ["**", "__"].into_iter().find(|m| rest.starts_with(m)).filter(|m| emphasis(text, i, m, bold_by == Some(*m))) {
            push(job, &mut run, bold, italic, strike);
            bold_by = if bold_by == Some(mark) { None } else { Some(mark) };
            bold = !bold;
            chars.next();
        } else if let Some(mark) = ["*", "_"].into_iter().find(|m| rest.starts_with(m)).filter(|m| emphasis(text, i, m, italic_by == Some(*m))) {
            push(job, &mut run, bold, italic, strike);
            italic_by = if italic_by == Some(mark) { None } else { Some(mark) };
            italic = !italic;
        } else if c == '_' || c == '*' {
            // Marks that open nothing: the whole run of them as written.
            run.push(c);
            while chars.peek().is_some_and(|&(_, n)| n == c) {
                run.push(chars.next().unwrap().1);
            }
        } else if c == '`' {
            if let Some(end) = rest[1..].find('`') {
                push(job, &mut run, bold, italic, strike);
                let mut f = egui::TextFormat::simple(FontId::monospace(size * 0.92), base);
                f.background = code_bg;
                job.append(&rest[1..1 + end], 0.0, f);
                for _ in 0..end + 1 {
                    chars.next();
                }
            } else {
                run.push(c);
            }
        } else if c == '[' {
            // [text](link): the text, as a link would look.
            match (rest.find("]("), rest.find(')')) {
                (Some(a), Some(b)) if a < b => {
                    push(job, &mut run, bold, italic, strike);
                    let mut f = egui::TextFormat::simple(FontId::proportional(size), link);
                    f.underline = Stroke::new(1.0, link);
                    job.append(&rest[1..a], 0.0, f);
                    for _ in 0..b {
                        chars.next();
                    }
                }
                _ => run.push(c),
            }
        } else {
            run.push(c);
        }
    }
    push(job, &mut run, bold, italic, strike);
}

/// Markdown laid out: headings, lists, quotes, code blocks, rules,
/// paragraphs.
pub fn markdown(ui: &mut egui::Ui, text: &str) {
    if text.trim().is_empty() {
        ui.label(RichText::new(t("Пустой текстовый блок: дважды щёлкните, чтобы написать", "An empty text cell: double-click to write")).weak().italics());
        return;
    }
    let body = 14.0;
    let mut code: Option<Vec<&str>> = None;
    let all: Vec<&str> = text.lines().collect();
    let mut at = 0;
    while at < all.len() {
        let line = all[at];
        at += 1;
        // A table: its lines of | cells | together (the --- line under the
        // header left out).
        if code.is_none() && line.trim_start().starts_with('|') {
            let mut rows: Vec<Vec<String>> = Vec::new();
            let mut l = line;
            loop {
                let cells: Vec<String> = l.trim().trim_matches('|').split('|').map(|c| c.trim().to_string()).collect();
                if !cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':'))) {
                    rows.push(cells);
                }
                if at < all.len() && all[at].trim_start().starts_with('|') {
                    l = all[at];
                    at += 1;
                } else {
                    break;
                }
            }
            egui::Frame::NONE.stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)).corner_radius(4).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                egui::Grid::new(ui.next_auto_id()).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
                    for (k, r) in rows.iter().enumerate() {
                        for c in r {
                            let mut job = LayoutJob::default();
                            inline(ui, c, body, k == 0, &mut job);
                            ui.label(job);
                        }
                        ui.end_row();
                    }
                });
            });
            continue;
        }
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(lines) => {
                    egui::Frame::NONE.fill(ui.visuals().code_bg_color).corner_radius(4).inner_margin(6).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(lines.join("\n")).monospace());
                    });
                }
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(c) = code.as_mut() {
            c.push(line);
            continue;
        }
        let l = line.trim_end();
        if l.trim().is_empty() {
            ui.add_space(4.0);
            continue;
        }
        let hashes = l.chars().take_while(|c| *c == '#').count();
        let mut job = LayoutJob::default();
        job.wrap.max_width = ui.available_width();
        if (1..=6).contains(&hashes) && l[hashes..].starts_with(' ') {
            let size = [22.0, 19.0, 16.5, 15.0, 14.0, 13.0][hashes - 1];
            inline(ui, l[hashes..].trim(), size, true, &mut job);
            ui.add_space(2.0);
            ui.label(job);
            if hashes <= 2 {
                let r = ui.min_rect();
                ui.painter().hline(r.x_range(), ui.cursor().top(), Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color));
                ui.add_space(3.0);
            }
        } else if l.trim() == "---" || l.trim() == "***" {
            ui.separator();
        } else if let Some((done, rest)) = ["- [ ] ", "- [x] ", "- [X] "].iter().find_map(|m| l.trim_start().strip_prefix(m).map(|r| (m.as_bytes()[3] != b' ', r))) {
            // A checklist's item: its box, ticked or not.
            ui.horizontal_wrapped(|ui| {
                ui.add_space(6.0);
                let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                let v = ui.visuals();
                ui.painter().rect_stroke(r.shrink(1.0), 3.0, Stroke::new(1.2, v.text_color()), egui::StrokeKind::Inside);
                if done {
                    let p = |x: f32, y: f32| egui::pos2(r.left() + x * r.width(), r.top() + y * r.height());
                    ui.painter().add(egui::Shape::line(vec![p(0.25, 0.52), p(0.43, 0.7), p(0.76, 0.32)], Stroke::new(1.8, v.hyperlink_color)));
                }
                inline(ui, rest, body, false, &mut job);
                ui.label(job);
            });
        } else if let Some(rest) = l.trim_start().strip_prefix("- ").or_else(|| l.trim_start().strip_prefix("* ")) {
            let indent = (l.len() - l.trim_start().len()) as f32 * 6.0;
            ui.horizontal_wrapped(|ui| {
                ui.add_space(indent + 6.0);
                ui.label("•");
                inline(ui, rest, body, false, &mut job);
                ui.label(job);
            });
        } else if let Some((num, rest)) = l.trim_start().split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(6.0);
                ui.label(format!("{num}."));
                inline(ui, rest, body, false, &mut job);
                ui.label(job);
            });
        } else if let Some(rest) = l.trim_start().strip_prefix("> ") {
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(3.0, 18.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 1.0, Color32::GRAY);
                inline(ui, rest, body, false, &mut job);
                ui.label(job);
            });
        } else {
            inline(ui, l, body, false, &mut job);
            ui.label(job);
        }
    }
    if let Some(lines) = code {
        ui.label(RichText::new(lines.join("\n")).monospace());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text as laid out, and which bits came out italic.
    fn laid(md: &str) -> (String, Vec<String>) {
        let ctx = egui::Context::default();
        let mut job = LayoutJob::default();
        let mut out = ctx.run_ui(Default::default(), |ui| inline(ui, md, 14.0, false, &mut job));
        out.textures_delta.clear();
        let italic = job.sections.iter().filter(|s| s.format.italics).map(|s| job.text[s.byte_range.start.0..s.byte_range.end.0].to_string()).collect();
        (job.text, italic)
    }

    #[test]
    fn underscores_in_words_stay() {
        assert_eq!(laid("my_table_name and t_1").0, "my_table_name and t_1");
        assert_eq!(laid("a lone _ here").0, "a lone _ here");
        assert_eq!(laid("_tmp table").0, "_tmp table");
        let (text, it) = laid("this is _very_ nice, *so* sure");
        assert_eq!(text, "this is very nice, so sure");
        assert_eq!(it, vec!["very".to_string(), "so".to_string()]);
        assert_eq!(laid("snake__case__name").0, "snake__case__name");
        assert_eq!(laid(r"\_escaped\_ and \*star\*").0, "_escaped_ and *star*");
        assert_eq!(laid("x * y * z").0, "x * y * z");
    }
}
