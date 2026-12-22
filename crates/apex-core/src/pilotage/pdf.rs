//! Écriture des PDF d'export : un titre, puis des tableaux encadrés (libellé/valeur par ligne
//! pour les listes, sections titrées et tableaux à en-tête pour la fiche d'intervention).
//!
//! Génération seule (aucun PDF n'est lu) : `pdf-writer` pour la structure, `skrifa` pour
//! les métriques et `subsetter` pour n'embarquer que les glyphes employés des polices
//! Liberation Sans. Les codes écrits dans les pages sont les glyphes du sous-ensemble ; une
//! table `ToUnicode` par police garde le texte sélectionnable et recherchable.
use crate::MaintError;
use flate2::{write::ZlibEncoder, Compression};
use pdf_writer::{
    types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap},
    Content, Filter, Name, Pdf, Rect, Ref, Str, TextStr,
};
use skrifa::{
    instance::{LocationRef, Size},
    metrics::{GlyphMetrics, Metrics},
    prelude::{FontRef, MetadataProvider},
    GlyphId,
};
use std::{collections::BTreeMap, io::Write};
use subsetter::GlyphRemapper;

const REGULAR: &[u8] = include_bytes!("../../assets/fonts/LiberationSans-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../assets/fonts/LiberationSans-Bold.ttf");
/// Points PDF par millimètre.
const MM: f32 = 72. / 25.4;
const MARGIN: f32 = 10. * MM;
const PADDING: f32 = MM;
const TITLE_SIZE: f32 = 16.;
const BODY_SIZE: f32 = 9.;
const HEADING_SIZE: f32 = 11.;
/// Colonnes libellé/valeur.
const FIELD_WIDTHS: [f32; 2] = [0.25, 0.75];
const SYSTEM_INFO: SystemInfo<'static> = SystemInfo {
    registry: Str(b"Adobe"),
    ordering: Str(b"Identity"),
    supplement: 0,
};

fn fail(e: impl std::fmt::Display) -> MaintError {
    MaintError::Internal(format!("Génération du document impossible : {e}"))
}

fn deflate(data: &[u8]) -> Result<Vec<u8>, MaintError> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).map_err(fail)?;
    encoder.finish().map_err(fail)
}

struct Font {
    data: &'static [u8],
    charmap: skrifa::charmap::Charmap<'static>,
    /// Mesures en unités de la police.
    metrics: Metrics,
    advances: GlyphMetrics<'static>,
    /// Nom de la ressource dans les pages.
    resource: Name<'static>,
    /// Nom PostScript, préfixé de l'étiquette de sous-ensemble.
    base: &'static str,
    remapper: GlyphRemapper,
    /// Épaisseur des fûts (`/StemV`).
    stem: f32,
    /// Glyphe du sous-ensemble vers caractère (table `ToUnicode`).
    unicode: BTreeMap<u16, char>,
}

impl Font {
    fn new(
        data: &'static [u8],
        resource: Name<'static>,
        base: &'static str,
        stem: f32,
    ) -> Result<Self, MaintError> {
        let font = FontRef::new(data).map_err(fail)?;
        Ok(Self {
            data,
            charmap: font.charmap(),
            metrics: font.metrics(Size::unscaled(), LocationRef::default()),
            advances: font.glyph_metrics(Size::unscaled(), LocationRef::default()),
            resource,
            base,
            remapper: GlyphRemapper::new(),
            stem,
            unicode: BTreeMap::new(),
        })
    }

    /// Police absente du caractère : une espace ou un trait d'union équivalent le remplace,
    /// à défaut `?`.
    fn glyph(&self, c: char) -> (GlyphId, char) {
        let known = |c: char| {
            self.charmap
                .map(c)
                .filter(|id| *id != GlyphId::NOTDEF)
                .map(|id| (id, c))
        };
        let substitute = match c {
            c if c.is_whitespace() => ' ',
            '\u{2010}' | '\u{2011}' => '-',
            _ => '?',
        };
        known(c)
            .or_else(|| known(substitute))
            .unwrap_or((GlyphId::NOTDEF, '?'))
    }

    /// Conversion des unités de la police en millièmes de cadratin.
    fn scale(&self, units: f32) -> f32 {
        units * 1000. / f32::from(self.metrics.units_per_em)
    }

    fn advance(&self, id: GlyphId) -> f32 {
        self.scale(self.advances.advance_width(id).unwrap_or(0.))
    }

    fn width(&self, text: &str, size: f32) -> f32 {
        text.chars()
            .map(|c| self.advance(self.glyph(c).0))
            .sum::<f32>()
            * size
            / 1000.
    }

    fn ascent(&self, size: f32) -> f32 {
        self.scale(self.metrics.ascent) * size / 1000.
    }

    fn line_height(&self, size: f32) -> f32 {
        let units = self.metrics.ascent - self.metrics.descent + self.metrics.leading;
        self.scale(units) * size / 1000.
    }

    /// Codes sur deux octets du texte, en enregistrant les glyphes employés.
    fn encode(&mut self, text: &str) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(text.len() * 2);
        for c in text.chars() {
            // Les espaces insécables ne servent qu'à la coupure des lignes.
            let c = if matches!(c, '\u{a0}' | '\u{202f}') {
                ' '
            } else {
                c
            };
            let (id, c) = self.glyph(c);
            // Police TrueType : au plus 65 535 glyphes.
            let new = self.remapper.remap(id.to_u32() as u16);
            // Glyphe partagé (espace et espace insécable) : le plus petit point de code.
            let known = self.unicode.entry(new).or_insert(c);
            *known = (*known).min(c);
            bytes.extend(new.to_be_bytes());
        }
        bytes
    }

    fn write(&self, pdf: &mut Pdf, ids: [Ref; 5]) -> Result<(), MaintError> {
        let [type0, cid, descriptor, file, cmap] = ids;
        let base = Name(self.base.as_bytes());
        pdf.type0_font(type0)
            .base_font(base)
            .encoding_predefined(Name(b"Identity-H"))
            .descendant_font(cid)
            .to_unicode(cmap);
        let widths: Vec<f32> = self
            .remapper
            .remapped_gids()
            .map(|old| self.advance(GlyphId::from(old)))
            .collect();
        {
            let mut font = pdf.cid_font(cid);
            font.subtype(CidFontType::Type2)
                .base_font(base)
                .system_info(SYSTEM_INFO)
                .font_descriptor(descriptor)
                .cid_to_gid_map_predefined(Name(b"Identity"));
            font.widths().consecutive(0, widths);
        }
        let bbox = self
            .metrics
            .bounds
            .ok_or_else(|| fail("police sans boîte englobante"))?;
        let scaled = |v: f32| self.scale(v);
        let ascent = self.metrics.ascent;
        pdf.font_descriptor(descriptor)
            .name(base)
            .flags(FontFlags::SYMBOLIC)
            .bbox(Rect::new(
                scaled(bbox.x_min),
                scaled(bbox.y_min),
                scaled(bbox.x_max),
                scaled(bbox.y_max),
            ))
            .italic_angle(self.metrics.italic_angle)
            .ascent(scaled(ascent))
            .descent(scaled(self.metrics.descent))
            .cap_height(scaled(self.metrics.cap_height.unwrap_or(ascent)))
            .stem_v(self.stem)
            .font_file2(file);
        let subset = subsetter::subset(self.data, 0, &self.remapper).map_err(fail)?;
        let length = i32::try_from(subset.len()).map_err(fail)?;
        let compressed = deflate(&subset)?;
        pdf.stream(file, &compressed)
            .filter(Filter::FlateDecode)
            .pair(Name(b"Length1"), length);
        let mut map = UnicodeCmap::<u16>::new(Name(b"Adobe-Identity-UCS"), SYSTEM_INFO);
        for (&glyph, &c) in &self.unicode {
            map.pair(glyph, c);
        }
        let map = deflate(&map.finish().into_vec())?;
        pdf.cmap(cmap, &map).filter(Filter::FlateDecode);
        Ok(())
    }
}

/// Retours à la ligne unifiés, tabulations en espaces, autres caractères de contrôle et
/// invisibles (liants, sélecteurs de variante) retirés.
fn clean(text: &str) -> String {
    // Ponctuation haute et guillemets français : pas de coupure entre le signe et son mot.
    let mut joined = text.replace("\r\n", "\n").replace("« ", "«\u{a0}");
    for mark in ["»", ":", ";", "!", "?"] {
        joined = joined.replace(&format!(" {mark}"), &format!("\u{a0}{mark}"));
    }
    joined
        .chars()
        .filter_map(|c| match c {
            '\r' | '\n' | '\u{2028}' | '\u{2029}' => Some('\n'),
            '\t' => Some(' '),
            '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Découpe en lignes d'au plus `max` points : aux espaces, et à défaut au milieu d'un mot
/// plus large que la colonne. L'espace insécable ne coupe pas.
fn wrap(font: &Font, text: &str, size: f32, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in clean(text).split('\n') {
        let first = lines.len();
        let mut line = String::new();
        let mut used = 0.;
        let mut rest = paragraph;
        while !rest.is_empty() {
            let space = rest.starts_with(' ');
            let end = rest.find(|c| (c == ' ') != space).unwrap_or(rest.len());
            let (token, tail) = rest.split_at(end);
            rest = tail;
            let width = font.width(token, size);
            if used + width <= max {
                line.push_str(token);
                used += width;
                continue;
            }
            if !line.trim().is_empty() {
                lines.push(line.trim_end().to_string());
            }
            line.clear();
            used = 0.;
            if space {
                continue;
            }
            for c in token.chars() {
                let width = font.width(c.encode_utf8(&mut [0; 4]), size);
                if used + width > max && !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    used = 0.;
                }
                line.push(c);
                used += width;
            }
        }
        if !line.trim().is_empty() || lines.len() == first {
            lines.push(line.trim_end().to_string());
        }
    }
    lines
}

struct Layout {
    regular: Font,
    bold: Font,
    width: f32,
    height: f32,
    content: Content,
    /// Flux des pages terminées, compressés.
    pages: Vec<Vec<u8>>,
    /// Ordonnée du haut de la prochaine ligne.
    y: f32,
}

impl Layout {
    fn top(&self) -> f32 {
        self.height - MARGIN
    }

    fn new_content() -> Content {
        let mut content = Content::new();
        content.set_line_width(0.1 * MM);
        content
    }

    fn new_page(&mut self) -> Result<(), MaintError> {
        let content = std::mem::replace(&mut self.content, Self::new_content());
        self.pages.push(deflate(&content.finish().into_vec())?);
        self.y = self.top();
        Ok(())
    }

    /// Écrit une ligne dont le haut est à l'ordonnée `top`.
    fn text(content: &mut Content, font: &mut Font, size: f32, x: f32, top: f32, text: &str) {
        if text.is_empty() {
            return;
        }
        let baseline = top - font.ascent(size);
        let codes = font.encode(text);
        content
            .begin_text()
            .set_font(font.resource, size)
            .set_text_matrix([1., 0., 0., 1., x, baseline])
            .show(Str(&codes))
            .end_text();
    }

    fn title(&mut self, title: &str) -> Result<(), MaintError> {
        let height = self.bold.line_height(TITLE_SIZE);
        for line in wrap(&self.bold, title, TITLE_SIZE, self.width - 2. * MARGIN) {
            if self.y - height < MARGIN {
                self.new_page()?;
            }
            Self::text(
                &mut self.content,
                &mut self.bold,
                TITLE_SIZE,
                MARGIN,
                self.y,
                &line,
            );
            self.y -= height;
        }
        Ok(())
    }

    /// Découpe chaque cellule à la largeur de sa colonne (fractions de la largeur utile).
    fn cells(&self, widths: &[f32], texts: &[&str], bold: bool) -> Vec<(f32, Vec<String>)> {
        let table = self.width - 2. * MARGIN;
        let font = if bold { &self.bold } else { &self.regular };
        widths
            .iter()
            .zip(texts)
            .map(|(share, text)| {
                let width = table * share;
                (width, wrap(font, text, BODY_SIZE, width - 2. * PADDING))
            })
            .collect()
    }

    /// Hauteur d'une ligne de tableau dont les cellules sont découpées.
    fn block(&self, cells: &[(f32, Vec<String>)]) -> f32 {
        let lines = cells.iter().map(|(_, l)| l.len()).max().unwrap_or(0);
        lines as f32 * self.regular.line_height(BODY_SIZE) + 2. * PADDING
    }

    /// Trace les lignes `done..done + take` des cellules et descend d'autant.
    fn draw(&mut self, cells: &[(f32, Vec<String>)], done: usize, take: usize, head: bool) {
        let height = self.regular.line_height(BODY_SIZE);
        let block = take as f32 * height + 2. * PADDING;
        let mut x = MARGIN;
        for (width, lines) in cells {
            if head {
                self.content.set_fill_gray(0.9);
                self.content.rect(x, self.y - block, *width, block);
                self.content.fill_nonzero();
                self.content.set_fill_gray(0.);
            }
            self.content.rect(x, self.y - block, *width, block).stroke();
            let font = if head {
                &mut self.bold
            } else {
                &mut self.regular
            };
            for (i, line) in lines.iter().skip(done).take(take).enumerate() {
                Self::text(
                    &mut self.content,
                    font,
                    BODY_SIZE,
                    x + PADDING,
                    self.y - PADDING - i as f32 * height,
                    line,
                );
            }
            x += width;
        }
        self.y -= block;
    }

    /// Une ligne de tableau. Elle passe entière à la page suivante si elle y tient ; plus haute
    /// qu'une page, elle est répartie sur plusieurs, chaque partie encadrée. L'en-tête éventuel
    /// (déjà tracé avant la première ligne) est répété en haut de chaque nouvelle page.
    fn row(
        &mut self,
        widths: &[f32],
        texts: &[&str],
        header: Option<&[(f32, Vec<String>)]>,
    ) -> Result<(), MaintError> {
        let cells = self.cells(widths, texts, false);
        let height = self.regular.line_height(BODY_SIZE);
        let count = cells.iter().map(|(_, l)| l.len()).max().unwrap_or(0);
        let repeated = header.map_or(0., |h| self.block(h));
        let page = ((self.top() - MARGIN - repeated - 2. * PADDING) / height) as usize;
        let mut done = 0;
        while done < count {
            let room = ((self.y - MARGIN - 2. * PADDING) / height).max(0.) as usize;
            let left = count - done;
            if left > room && (room == 0 || (done == 0 && count <= page)) {
                self.new_page()?;
                if let Some(header) = header {
                    let lines = header.iter().map(|(_, l)| l.len()).max().unwrap_or(0);
                    self.draw(header, 0, lines, true);
                }
                continue;
            }
            let take = left.min(room);
            self.draw(&cells, done, take, false);
            done += take;
        }
        Ok(())
    }

    /// Titre de section, gardé sur la même page que les `following` points qui le suivent.
    fn heading(&mut self, text: &str, following: f32) -> Result<(), MaintError> {
        let height = self.bold.line_height(HEADING_SIZE);
        let gap = self.regular.line_height(BODY_SIZE);
        let lines = wrap(&self.bold, text, HEADING_SIZE, self.width - 2. * MARGIN);
        let needed = gap + lines.len() as f32 * height + PADDING + following;
        if self.y - needed < MARGIN {
            self.new_page()?;
        } else {
            self.y -= gap;
        }
        for line in lines {
            Self::text(
                &mut self.content,
                &mut self.bold,
                HEADING_SIZE,
                MARGIN,
                self.y,
                &line,
            );
            self.y -= height;
        }
        self.y -= PADDING;
        Ok(())
    }

    /// Place à réserver sous un titre pour ne pas le séparer de son contenu.
    fn following(&self, section: &Section) -> f32 {
        // Au-delà, la première ligne sera de toute façon répartie sur deux pages.
        let cap = 6. * self.regular.line_height(BODY_SIZE);
        let height = match &section.body {
            Body::Fields(fields) => fields.first().map_or(0., |(label, value)| {
                self.block(&self.cells(&FIELD_WIDTHS, &[label, value], false))
            }),
            Body::Table {
                widths,
                header,
                rows,
            } => {
                let first = rows.first().map_or(0., |row| {
                    let texts: Vec<&str> = row.iter().map(String::as_str).collect();
                    self.block(&self.cells(widths, &texts, false))
                });
                self.block(&self.cells(widths, header, true)) + first
            }
        };
        height.min(cap)
    }

    fn section(&mut self, section: &Section) -> Result<(), MaintError> {
        let following = self.following(section);
        self.heading(&section.title, following)?;
        match &section.body {
            Body::Fields(fields) => {
                for (label, value) in fields {
                    self.row(&FIELD_WIDTHS, &[label, value], None)?;
                }
            }
            Body::Table {
                widths,
                header,
                rows,
            } => {
                let head = self.cells(widths, header, true);
                let lines = head.iter().map(|(_, l)| l.len()).max().unwrap_or(0);
                self.draw(&head, 0, lines, true);
                for row in rows {
                    let texts: Vec<&str> = row.iter().map(String::as_str).collect();
                    self.row(widths, &texts, Some(&head))?;
                }
            }
        }
        Ok(())
    }
    fn finish(mut self, title: &str) -> Result<Vec<u8>, MaintError> {
        self.new_page()?;
        let mut next = 0;
        let mut id = || {
            next += 1;
            Ref::new(next)
        };
        let (catalog, tree, info) = (id(), id(), id());
        let regular = [id(), id(), id(), id(), id()];
        let bold = [id(), id(), id(), id(), id()];
        let pages: Vec<(Ref, Ref)> = self.pages.iter().map(|_| (id(), id())).collect();
        let mut pdf = Pdf::new();
        pdf.catalog(catalog).pages(tree).lang(TextStr("fr-FR"));
        pdf.document_info(info)
            .title(TextStr(title))
            .producer(TextStr("Apex Maint"));
        pdf.pages(tree)
            .kids(pages.iter().map(|(page, _)| *page))
            .count(i32::try_from(pages.len()).map_err(fail)?);
        for (&(page, stream), data) in pages.iter().zip(&self.pages) {
            {
                let mut writer = pdf.page(page);
                writer
                    .parent(tree)
                    .media_box(Rect::new(0., 0., self.width, self.height))
                    .contents(stream);
                writer
                    .resources()
                    .fonts()
                    .pair(self.regular.resource, regular[0])
                    .pair(self.bold.resource, bold[0]);
            }
            pdf.stream(stream, data).filter(Filter::FlateDecode);
        }
        self.regular.write(&mut pdf, regular)?;
        self.bold.write(&mut pdf, bold)?;
        Ok(pdf.finish())
    }
}

/// Section titrée d'un document structuré.
pub(super) struct Section {
    pub title: String,
    pub body: Body,
}

/// Contenu d'une section.
pub(super) enum Body {
    /// Couples libellé/valeur.
    Fields(Vec<(&'static str, String)>),
    /// Tableau à en-tête, répété sur chaque page ; les largeurs sont des fractions de la page.
    Table {
        widths: &'static [f32],
        header: &'static [&'static str],
        rows: Vec<Vec<String>>,
    },
}

/// Mise en page A4 vierge, titre écrit.
fn layout(title: &str, landscape: bool) -> Result<Layout, MaintError> {
    let (width, height) = if landscape {
        (297. * MM, 210. * MM)
    } else {
        (210. * MM, 297. * MM)
    };
    let mut layout = Layout {
        regular: Font::new(REGULAR, Name(b"F1"), "APEXAA+LiberationSans", 80.)?,
        bold: Font::new(BOLD, Name(b"F2"), "APEXAB+LiberationSans-Bold", 120.)?,
        width,
        height,
        content: Layout::new_content(),
        pages: Vec::new(),
        y: height - MARGIN,
    };
    layout.title(title)?;
    Ok(layout)
}

/// Liste : `records` fournit, pour chaque ligne exportée, ses couples libellé/valeur.
pub(super) fn render<'a>(
    title: &str,
    records: impl IntoIterator<Item = Vec<(&'a str, String)>>,
    landscape: bool,
) -> Result<Vec<u8>, MaintError> {
    let mut layout = layout(title, landscape)?;
    // Air entre le titre et le premier tableau.
    layout.y -= PADDING * 2.;
    let page = layout.top() - MARGIN;
    for record in records {
        // Un enregistrement qui tient sur une page n'est pas coupé entre deux.
        let height: f32 = record
            .iter()
            .map(|(label, value)| {
                layout.block(&layout.cells(&FIELD_WIDTHS, &[label, value], false))
            })
            .sum();
        if height <= page && layout.y - height < MARGIN {
            layout.new_page()?;
        }
        for (label, value) in record {
            layout.row(&FIELD_WIDTHS, &[label, &value], None)?;
        }
        // Interligne entre deux tableaux.
        layout.y -= layout.regular.line_height(BODY_SIZE);
    }
    layout.finish(title)
}

/// Document structuré en sections, au format portrait (fiche d'intervention).
pub(super) fn document(title: &str, sections: &[Section]) -> Result<Vec<u8>, MaintError> {
    let mut layout = layout(title, false)?;
    for section in sections {
        layout.section(section)?;
    }
    layout.finish(title)
}
#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::ZlibDecoder;
    use std::io::Read;

    /// Un texte écrit dans une page : position, corps, police et caractères relus.
    struct Run {
        page: usize,
        x: f32,
        y: f32,
        size: f32,
        font: String,
        text: String,
    }

    struct Document {
        media: [f32; 2],
        pages: usize,
        runs: Vec<Run>,
        /// Rectangles (page, x, y, largeur, hauteur).
        frames: Vec<(usize, [f32; 4])>,
        objects: BTreeMap<i32, (String, Vec<u8>)>,
    }

    impl Document {
        fn text(&self) -> String {
            self.runs
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        }
    }

    fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
        data.windows(needle.len()).position(|w| w == needle)
    }

    fn reference(dict: &str, key: &str) -> i32 {
        let after = dict.split(key).nth(1).expect(key);
        after.split_whitespace().next().unwrap().parse().unwrap()
    }

    /// Objets indirects du fichier : dictionnaire et flux décompressé.
    fn objects(bytes: &[u8]) -> BTreeMap<i32, (String, Vec<u8>)> {
        let mut out = BTreeMap::new();
        let mut rest = bytes;
        while let Some(at) = find(rest, b" 0 obj\n") {
            let start = rest[..at].iter().rposition(|&b| b == b'\n').unwrap() + 1;
            let id = std::str::from_utf8(&rest[start..at])
                .unwrap()
                .parse()
                .unwrap();
            rest = &rest[at + 7..];
            let end = find(rest, b"endobj\n").unwrap();
            let (dict, data) = match find(&rest[..end], b"\nstream\n") {
                Some(s) => {
                    let dict = String::from_utf8_lossy(&rest[..s]).into_owned();
                    let length = reference(&dict, "/Length ") as usize;
                    let raw = &rest[s + 8..s + 8 + length];
                    assert!(dict.contains("/FlateDecode"));
                    let mut data = Vec::new();
                    ZlibDecoder::new(raw).read_to_end(&mut data).unwrap();
                    rest = &rest[s + 8 + length..];
                    (dict, data)
                }
                None => {
                    let dict = String::from_utf8_lossy(&rest[..end]).into_owned();
                    rest = &rest[end..];
                    (dict, Vec::new())
                }
            };
            out.insert(id, (dict, data));
        }
        out
    }

    fn to_unicode(map: &[u8]) -> BTreeMap<u16, char> {
        String::from_utf8_lossy(map)
            .lines()
            .filter_map(|line| {
                let (glyph, code) = line
                    .strip_prefix('<')?
                    .strip_suffix('>')?
                    .split_once("> <")?;
                if code.contains('<') || code.len() != 4 {
                    return None;
                }
                Some((
                    u16::from_str_radix(glyph, 16).ok()?,
                    char::from_u32(u32::from_str_radix(code, 16).ok()?)?,
                ))
            })
            .collect()
    }

    /// Chaîne PDF (littérale ou hexadécimale) en tête de `data`, et sa longueur écrite.
    fn pdf_string(data: &[u8]) -> (Vec<u8>, usize) {
        if data[0] == b'<' {
            let end = find(data, b">").unwrap();
            let bytes = data[1..end]
                .chunks(2)
                .map(|h| u8::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap())
                .collect();
            return (bytes, end + 1);
        }
        let (mut out, mut i, mut depth) = (Vec::new(), 1, 0);
        loop {
            match data[i] {
                b'\\' => {
                    i += 1;
                    match data[i] {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'0'..=b'7' => {
                            let octal = std::str::from_utf8(&data[i..i + 3]).unwrap();
                            out.push(u8::from_str_radix(octal, 8).unwrap());
                            i += 2;
                        }
                        other => out.push(other),
                    }
                }
                b')' if depth == 0 => return (out, i + 1),
                c => {
                    depth += i32::from(c == b'(') - i32::from(c == b')');
                    out.push(c);
                }
            }
            i += 1;
        }
    }

    /// Relit les pages en interprétant les opérateurs `Tf`, `Tm`, `Tj` et `re`.
    fn read(bytes: &[u8]) -> Document {
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(bytes.ends_with(b"%%EOF"));
        let objects = objects(bytes);
        let tree = objects
            .values()
            .find(|(d, _)| d.contains("/Type /Pages"))
            .unwrap();
        let kids = tree.0.split('[').nth(1).unwrap().split(']').next().unwrap();
        let kids: Vec<i32> = kids
            .split_whitespace()
            .collect::<Vec<_>>()
            .chunks(3)
            .map(|c| c[0].parse().unwrap())
            .collect();
        let mut document = Document {
            media: [0.; 2],
            pages: kids.len(),
            runs: Vec::new(),
            frames: Vec::new(),
            objects: BTreeMap::new(),
        };
        for (page, id) in kids.iter().enumerate() {
            let dict = &objects[id].0;
            let media = dict.split("/MediaBox [").nth(1).unwrap();
            let media: Vec<f32> = media
                .split(']')
                .next()
                .unwrap()
                .split_whitespace()
                .map(|v| v.parse().unwrap())
                .collect();
            document.media = [media[2], media[3]];
            let fonts: BTreeMap<&str, BTreeMap<u16, char>> = ["F1", "F2"]
                .into_iter()
                .map(|name| {
                    let font = reference(dict, &format!("/{name} "));
                    let map = reference(&objects[&font].0, "/ToUnicode ");
                    (name, to_unicode(&objects[&map].1))
                })
                .collect();
            let content = &objects[&reference(dict, "/Contents ")].1;
            let (mut operands, mut font, mut size) = (Vec::<String>::new(), String::new(), 0.);
            let (mut at, mut pending, mut i) = ([0.; 2], Vec::new(), 0);
            while i < content.len() {
                match content[i] {
                    b' ' | b'\n' => i += 1,
                    b'(' | b'<' => {
                        let (string, length) = pdf_string(&content[i..]);
                        pending = string;
                        i += length;
                    }
                    _ => {
                        let length = content[i..]
                            .iter()
                            .position(|&b| matches!(b, b' ' | b'\n' | b'(' | b'<'))
                            .unwrap_or(content.len() - i);
                        let token = String::from_utf8_lossy(&content[i..i + length]).into_owned();
                        i += length;
                        let number = |back: usize| -> f32 {
                            operands[operands.len() - back].parse().unwrap()
                        };
                        match token.as_str() {
                            "Tf" => {
                                size = number(1);
                                font = operands[operands.len() - 2][1..].to_string();
                            }
                            "Tm" => at = [number(2), number(1)],
                            "Tj" => document.runs.push(Run {
                                page,
                                x: at[0],
                                y: at[1],
                                size,
                                font: font.clone(),
                                text: pending
                                    .chunks(2)
                                    .map(|c| {
                                        fonts[font.as_str()][&u16::from_be_bytes([c[0], c[1]])]
                                    })
                                    .collect(),
                            }),
                            "re" => document
                                .frames
                                .push((page, [number(4), number(3), number(2), number(1)])),
                            _ => {
                                operands.push(token);
                                continue;
                            }
                        }
                        operands.clear();
                    }
                }
            }
        }
        document.objects = objects;
        document
    }

    fn record(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    /// Tout reste dans les marges de 10 mm.
    fn assert_within_margins(document: &Document) {
        let [width, height] = document.media;
        for (_, [x, y, w, h]) in &document.frames {
            assert!(*x >= MARGIN - 0.01 && x + w <= width - MARGIN + 0.01);
            assert!(*y >= MARGIN - 0.01 && y + h <= height - MARGIN + 0.01);
        }
        let regular = Font::new(REGULAR, Name(b"F1"), "r", 80.).unwrap();
        let bold = Font::new(BOLD, Name(b"F2"), "b", 120.).unwrap();
        for run in &document.runs {
            let font = if run.font == "F1" { &regular } else { &bold };
            assert!(run.x >= MARGIN - 0.01);
            assert!(run.x + font.width(&run.text, run.size) <= width - MARGIN + 0.01);
            assert!(run.y >= MARGIN && run.y <= height - MARGIN);
        }
    }

    #[test]
    fn structure_polices_et_caracteres() {
        let accents = "Éléphant à l’œuvre : 12,50 € « déjà » ŒÇÈ";
        let bytes = render(
            "Essai français",
            [record(&[("Désignation", accents), ("Qté", "3")])],
            false,
        )
        .unwrap();
        let document = read(&bytes);
        assert_eq!(document.pages, 1);
        assert!((document.media[0] - 595.28).abs() < 0.01);
        assert!((document.media[1] - 841.89).abs() < 0.01);
        let title = &document.runs[0];
        assert_eq!(
            (title.text.as_str(), title.font.as_str(), title.size),
            ("Essai français", "F2", 16.)
        );
        assert!(document.runs[1..]
            .iter()
            .all(|r| r.font == "F1" && r.size == 9.));
        assert!(document.text().contains(accents));
        // Deux lignes de deux cellules, dans le rapport 1:3.
        assert_eq!(document.frames.len(), 4);
        assert!((document.frames[1].1[2] / document.frames[0].1[2] - 3.).abs() < 0.001);
        let dicts: Vec<&str> = document.objects.values().map(|(d, _)| d.as_str()).collect();
        let count = |needle: &str| dicts.iter().filter(|d| d.contains(needle)).count();
        assert_eq!(count("/Subtype /Type0"), 2);
        assert_eq!(count("/Subtype /CIDFontType2"), 2);
        assert_eq!(count("/FontFile2"), 2);
        // Sous-ensembles seulement, et fichier bien plus petit que les polices.
        assert!(bytes.len() < 60_000, "{} octets", bytes.len());
        for (dict, data) in document.objects.values() {
            if dict.contains("/Length1") {
                assert!(FontRef::new(data).is_ok());
            }
        }
        assert_within_margins(&document);
    }

    #[test]
    fn paysage_retours_a_la_ligne_et_mots_tres_longs() {
        let word = "A".repeat(700);
        let value = format!("première\r\ndeuxième\n\nquatrième\t(fin) \\ {word}");
        let document = read(&render("T", [record(&[("Champ", &value)])], true).unwrap());
        assert!((document.media[0] - 841.89).abs() < 0.01);
        let lines: Vec<&str> = document.runs[1..].iter().map(|r| r.text.as_str()).collect();
        assert!(lines.contains(&"première"));
        assert!(lines.contains(&"deuxième"));
        assert!(lines.contains(&"quatrième (fin) \\"));
        assert_eq!(lines.concat().matches('A').count(), 700);
        assert!(lines.iter().filter(|l| l.starts_with("AAA")).count() > 1);
        // La ligne vide de la valeur laisse un interligne.
        let y = |text: &str| document.runs.iter().find(|r| r.text == text).unwrap().y;
        let height = y("première") - y("deuxième");
        assert!((y("deuxième") - y("quatrième (fin) \\") - 2. * height).abs() < 0.01);
        assert_within_margins(&document);
    }

    #[test]
    fn pagination_sans_perte_ni_page_vide() {
        let tall = (1..=200)
            .map(|i| format!("ligne {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut records: Vec<_> = (0..40)
            .map(|i| record(&[("Code", &format!("DI-{i:03}")), ("Titre", "Panne")]))
            .collect();
        records.push(record(&[("Compte rendu", &tall)]));
        records.push(record(&[("Code", "FIN")]));
        let document = read(&render("Interventions", records, false).unwrap());
        assert!(document.pages >= 5);
        for page in 0..document.pages {
            assert!(document.runs.iter().any(|r| r.page == page));
            assert!(document.frames.iter().any(|f| f.0 == page));
        }
        let lines: Vec<&str> = document
            .runs
            .iter()
            .filter(|r| r.text.starts_with("ligne "))
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(lines.join("\n"), tall);
        for i in 0..40 {
            let code = format!("DI-{i:03}");
            assert_eq!(document.runs.iter().filter(|r| r.text == code).count(), 1);
        }
        assert_eq!(document.runs.last().unwrap().text, "FIN");
        // Aucun texte superposé.
        let mut places: Vec<(usize, i64, i64)> = document
            .runs
            .iter()
            .map(|r| (r.page, (r.x * 10.) as i64, (r.y * 10.) as i64))
            .collect();
        let total = places.len();
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len(), total);
        assert_within_margins(&document);
    }

    #[test]
    fn glyphe_absent_espace_insecable_et_controles() {
        let value = "1\u{a0}250\u{202f}h 漢 😀 a\u{0}b\u{7}";
        let document = read(&render("漢", [record(&[("x", value), ("y", "")])], false).unwrap());
        assert_eq!(document.runs[0].text, "?");
        let text = document.text();
        assert!(text.contains("? ?") && text.contains("ab"));
        assert_within_margins(&document);
        // Aucune ligne exportée : le titre seul.
        let empty = read(&render("Vide", Vec::new(), false).unwrap());
        assert_eq!((empty.pages, empty.text().as_str()), (1, "Vide"));
    }
}
