//! Relecture stricte d'un PDF produit, pour les tests seulement (inclus aussi par ceux du
//! serveur) : table `xref` et références vérifiées à la main, puis analyse et interprétation
//! des pages par `hayro`, indépendant du générateur.
//!
//! Toute lecture vérifie que rien ne sort des marges de 10 mm, qu'aucun texte n'en recouvre un
//! autre ni ne déborde de sa case, et qu'aucun caractère n'est sans correspondance.
use hayro::{
    hayro_interpret::{
        font::{Glyph, GlyphRun},
        hayro_cmap::BfString,
        interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image,
        ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask,
    },
    hayro_syntax::Pdf,
    kurbo::{Affine, BezPath, Point, Rect, Shape},
};
use std::sync::{Arc, Mutex};

const MARGIN: f64 = 10. * 72. / 25.4;
const TOLERANCE: f64 = 0.05;

/// Texte écrit d'un seul tenant (une ligne d'une case).
#[derive(Debug)]
pub struct Line {
    pub page: usize,
    pub x: f64,
    pub y: f64,
    pub right: f64,
    pub text: String,
}

pub struct Document {
    /// Largeur et hauteur de chaque page, en points.
    pub sizes: Vec<(f64, f64)>,
    /// Lignes dans l'ordre d'écriture.
    pub lines: Vec<Line>,
    /// Cadres des tableaux.
    pub frames: Vec<(usize, Rect)>,
}

/// Comparaison de textes indépendante des coupures de ligne et des espaces.
pub fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

impl Document {
    pub fn pages(&self) -> usize {
        self.sizes.len()
    }

    /// Tout le texte, dans l'ordre d'écriture, sans espaces.
    pub fn text(&self) -> String {
        squash(
            &self
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<String>(),
        )
    }

    pub fn page_text(&self, page: usize) -> String {
        squash(
            &self
                .lines
                .iter()
                .filter(|l| l.page == page)
                .map(|l| l.text.as_str())
                .collect::<String>(),
        )
    }

    /// `expected` est présent en entier : d'un seul tenant, ou dans une même colonne quand sa
    /// ligne de tableau est répartie sur plusieurs pages.
    pub fn contains(&self, expected: &str) -> bool {
        let expected = squash(expected);
        self.text().contains(&expected)
            || self.lines.iter().any(|first| {
                let column: String = self
                    .lines
                    .iter()
                    .filter(|l| (l.x - first.x).abs() < TOLERANCE)
                    .map(|l| l.text.as_str())
                    .collect();
                squash(&column).contains(&expected)
            })
    }

    pub fn assert_contains(&self, expected: &str) {
        assert!(
            self.contains(expected),
            "texte absent du PDF : {expected}\n{}",
            self.text()
        );
    }
}

struct Collector<'d> {
    page: usize,
    document: &'d mut Document,
}

impl<'a> Device<'a> for Collector<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, _: &DrawMode) {
        let frame = (props.transform * path.clone()).bounding_box();
        self.document.frames.push((self.page, frame));
    }
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let mut line = Line {
            page: self.page,
            x: f64::NAN,
            y: f64::NAN,
            right: f64::NAN,
            text: String::new(),
        };
        for glyph in run.glyphs() {
            let transform = props.transform * glyph.transform();
            let start = transform * Point::ZERO;
            let Glyph::Outline(outline) = &**glyph else {
                panic!("glyphe sans contour");
            };
            let advance = outline.advance_width().expect("chasse du glyphe");
            if line.text.is_empty() {
                (line.x, line.y) = (start.x, start.y);
            }
            line.right = (transform * Point::new(f64::from(advance), 0.)).x;
            match glyph.as_unicode().expect("caractère sans correspondance") {
                BfString::Char(c) => line.text.push(c),
                BfString::String(s) => line.text.push_str(&s),
            }
        }
        if !line.text.is_empty() {
            self.document.lines.push(line);
        }
    }
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).position(|w| w == needle)
}

/// En-tête, fin, table `xref` (chaque position désigne son objet) et références résolues.
fn check_structure(bytes: &[u8]) {
    assert!(bytes.starts_with(b"%PDF-1."), "en-tête");
    assert!(bytes.ends_with(b"%%EOF"), "fin de fichier");
    let at = bytes
        .windows(9)
        .rposition(|w| w == b"startxref")
        .expect("startxref");
    let start: usize = String::from_utf8_lossy(&bytes[at + 9..])
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .expect("position de la table xref");
    let table = String::from_utf8_lossy(&bytes[start..at]);
    let mut rows = table.lines();
    assert_eq!(rows.next(), Some("xref"));
    let header: Vec<&str> = rows.next().unwrap().split_whitespace().collect();
    assert_eq!(header[0], "0");
    let count: usize = header[1].parse().unwrap();
    for id in 0..count {
        let row: Vec<&str> = rows.next().unwrap().split_whitespace().collect();
        if id == 0 {
            assert_eq!(row[2], "f");
            continue;
        }
        assert_eq!(row[2], "n", "objet {id} libre");
        let offset: usize = row[0].parse().unwrap();
        assert!(
            bytes[offset..].starts_with(format!("{id} 0 obj").as_bytes()),
            "position de l'objet {id}"
        );
        // Références du dictionnaire (hors flux).
        let body = &bytes[offset..];
        let end = find(body, b"\nstream\n")
            .into_iter()
            .chain(find(body, b"endobj"))
            .min()
            .expect("objet non terminé");
        let dict = String::from_utf8_lossy(&body[..end]).replace(['[', ']', '<', '>'], " ");
        let words: Vec<&str> = dict.split_whitespace().skip(3).collect();
        for w in words.windows(3) {
            if w[1] == "0" && w[2] == "R" {
                let target: usize = w[0].parse().unwrap();
                assert!(
                    (1..count).contains(&target),
                    "référence pendante : {target}"
                );
            }
        }
    }
}

fn check_geometry(document: &Document) {
    for &(page, frame) in &document.frames {
        let (width, height) = document.sizes[page];
        assert!(
            frame.x0 >= MARGIN - TOLERANCE
                && frame.x1 <= width - MARGIN + TOLERANCE
                && frame.y0 >= MARGIN - TOLERANCE
                && frame.y1 <= height - MARGIN + TOLERANCE,
            "cadre hors des marges : {frame:?}"
        );
    }
    // Lignes rangées par page puis hauteur : seules les voisines peuvent se recouvrir.
    let mut ordered: Vec<&Line> = document.lines.iter().collect();
    ordered.sort_by(|a, b| a.page.cmp(&b.page).then(a.y.total_cmp(&b.y)));
    for (index, line) in ordered.iter().enumerate() {
        let (width, height) = document.sizes[line.page];
        assert!(
            line.x >= MARGIN - TOLERANCE
                && line.right <= width - MARGIN + TOLERANCE
                && line.y >= MARGIN
                && line.y <= height - MARGIN,
            "texte hors des marges : {line:?}"
        );
        let cell = document
            .frames
            .iter()
            .filter(|(page, f)| {
                *page == line.page && f.contains(Point::new(line.x + 0.5, line.y + 0.5))
            })
            .map(|(_, f)| f)
            .next();
        if let Some(cell) = cell {
            assert!(
                line.right <= cell.x1 + TOLERANCE,
                "texte débordant de sa case : {line:?} {cell:?}"
            );
        }
        for other in ordered[index + 1..]
            .iter()
            .take_while(|o| o.page == line.page && o.y - line.y < 6.)
        {
            assert!(
                line.right <= other.x + TOLERANCE || other.right <= line.x + TOLERANCE,
                "textes superposés : {line:?} {other:?}"
            );
        }
    }
}

/// Relit tout le document ; la moindre anomalie de structure ou de mise en page fait échouer.
pub fn read(bytes: &[u8]) -> Document {
    check_structure(bytes);
    let pdf = Pdf::new(bytes.to_vec()).expect("PDF illisible");
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let sink = warnings.clone();
    let settings = InterpreterSettings {
        warning_sink: Arc::new(move |w| sink.lock().unwrap().push(format!("{w:?}"))),
        ..Default::default()
    };
    let cache = InterpreterCache::new();
    let mut document = Document {
        sizes: Vec::new(),
        lines: Vec::new(),
        frames: Vec::new(),
    };
    for (page_index, page) in pdf.pages().iter().enumerate() {
        let media = page.media_box();
        document.sizes.push((media.x1, media.y1));
        let mut context = Context::new(
            Affine::IDENTITY,
            Rect::new(0., 0., media.x1, media.y1),
            &cache,
            page.xref(),
            settings.clone(),
        );
        let mut collector = Collector {
            page: page_index,
            document: &mut document,
        };
        interpret_page(page, &mut context, &mut collector);
    }
    assert!(!document.sizes.is_empty(), "aucune page");
    let warnings = warnings.lock().unwrap();
    assert!(warnings.is_empty(), "avertissements : {warnings:?}");
    check_geometry(&document);
    document
}

/// Écrit le PDF et un PNG par page dans `APEX_PDF_SAMPLES`, pour le contrôle visuel ; sans
/// cette variable, rien n'est écrit.
pub fn sample(name: &str, bytes: &[u8]) {
    let Some(dir) = std::env::var_os("APEX_PDF_SAMPLES") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.pdf")), bytes).unwrap();
    let pdf = Pdf::new(bytes.to_vec()).expect("PDF illisible");
    let cache = hayro::RenderCache::new();
    for (i, page) in pdf.pages().iter().enumerate() {
        let pixmap = hayro::render(
            page,
            &cache,
            &InterpreterSettings::default(),
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: 1.5,
                y_scale: 1.5,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        let png = pixmap.into_png().unwrap();
        std::fs::write(dir.join(format!("{name}-{}.png", i + 1)), png).unwrap();
    }
}
