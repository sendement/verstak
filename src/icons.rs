//! Icons (Lucide, ISC: see assets/icons/LICENSE), white, tinted as drawn.

use egui::{Color32, Rect, Ui, Vec2};

macro_rules! icons {
    ($($name:ident $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Ic { $($name),* }

        impl Ic {
            fn file(self) -> (&'static str, &'static [u8]) {
                match self { $(Ic::$name => (concat!("bytes://icons/", $file, ".svg"), include_bytes!(concat!("../assets/icons/", $file, ".svg")))),* }
            }
        }

        #[cfg(test)]
        pub const ALL: &[Ic] = &[$(Ic::$name),*];
    };
}

icons! {
    Files "files", Search "search", Project "project", File "file", Models "models", Run "run", RunAll "run_all", Stop "stop",
    Terminal "terminal", Site "site", Release "release", Notebook "notebook", Copy "copy", Trash "trash", Up "up", Down "down", Grip "grip",
    Restart "restart", Commands "commands", Look "look",
    Clear "clear", Plus "plus", Undo "undo",
    Branch "branch", Refresh "refresh", Push "push", Pull "pull", More "more", Compare "compare",
    Flask "flask", Eye "eye", Clone "clone",
    Bug "bug", Resume "resume", Over "over", Into "into", Out "out", Pause "pause",
}

pub fn image(ic: Ic, size: f32, tint: Color32) -> egui::Image<'static> {
    let (uri, bytes) = ic.file();
    egui::Image::from_bytes(uri, bytes).fit_to_exact_size(Vec2::splat(size)).tint(tint)
}

/// Painted in the middle of `rect`.
pub fn paint(ui: &Ui, rect: Rect, ic: Ic, size: f32, tint: Color32) {
    image(ic, size, tint).paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(size)));
}

#[cfg(test)]
mod tests {
    #[test]
    fn all_are_pictures() {
        for i in super::ALL {
            let (uri, b) = i.file();
            assert!(std::str::from_utf8(b).unwrap().contains("</svg>") && !std::str::from_utf8(b).unwrap().contains("currentColor"), "{uri}");
        }
    }
}
