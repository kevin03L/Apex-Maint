//! Lecture des fichiers à importer : CSV (encodage et séparateur détectés), XLSX/XLS et JSON.
//! Toutes les tailles sont bornées avant ou pendant la lecture.

use crate::MaintError;
use calamine::{Data, DataRef, Reader};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Cursor;

pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_ROWS: usize = 20_000;
pub const MAX_COLUMNS: usize = 200;
const MAX_CELL_CHARS: usize = 16_384;
const MAX_UNZIPPED_BYTES: u64 = 100 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 2_000;
const MAX_DATASETS: usize = 20;

/// Tableau brut : une feuille de classeur, un fichier CSV ou une liste JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Numéro, dans le fichier d'origine, de la première ligne de données.
    pub first_line: usize,
    /// Numéro d'origine de chaque ligne de données : les lignes vides et les cellules
    /// multilignes décalent la numérotation.
    #[serde(default)]
    pub lines: Vec<usize>,
}

impl Table {
    /// Numéro, dans le fichier d'origine, de la ligne de données d'indice `row`.
    pub fn line_of(&self, row: usize) -> usize {
        self.lines
            .get(row)
            .copied()
            .unwrap_or(self.first_line + row)
    }
}

/// Cellule débarrassée des espaces parasites : insécables ramenées à l'espace simple,
/// caractères invisibles supprimés, bords nettoyés.
pub fn clean(value: &str) -> String {
    let value: String = value
        .chars()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{feff}'))
        .map(|c| match c {
            '\u{a0}' | '\u{2007}' | '\u{202f}' => ' ',
            _ => c,
        })
        .collect();
    value.trim().to_string()
}

fn bad(message: impl Into<String>) -> MaintError {
    MaintError::BadRequest(message.into())
}

fn too_many_rows() -> MaintError {
    MaintError::PayloadTooLarge(format!("Plus de {MAX_ROWS} lignes : découpez le fichier"))
}

/// Lit un fichier d'après son contenu, l'extension ne servant qu'à départager le texte.
pub fn read(filename: &str, bytes: &[u8]) -> Result<(&'static str, Vec<Table>), MaintError> {
    if bytes.is_empty() {
        return Err(bad("Fichier vide"));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(MaintError::PayloadTooLarge(
            "Fichier trop volumineux (10 Mio au maximum)".into(),
        ));
    }
    let lower = filename.to_ascii_lowercase();
    let (format, tables) = if bytes.starts_with(b"PK\x03\x04") {
        ("xlsx", read_xlsx(bytes)?)
    } else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        ("xls", read_xls(bytes)?)
    } else {
        let text = decode(bytes)?;
        let first = text.trim_start().chars().next();
        if lower.ends_with(".json") || matches!(first, Some('{' | '[')) {
            ("json", read_json(&text)?)
        } else if lower.ends_with(".csv") || lower.ends_with(".txt") || lower.ends_with(".tsv") {
            ("csv", vec![read_csv(filename, &text)?])
        } else {
            return Err(MaintError::UnsupportedMediaType(
                "Format non pris en charge (CSV, XLSX, XLS ou JSON)".into(),
            ));
        }
    };
    let mut total = 0;
    let tables: Vec<Table> = tables.into_iter().filter(|t| !t.rows.is_empty()).collect();
    for table in &tables {
        total += table.rows.len();
        if table.headers.len() > MAX_COLUMNS {
            return Err(MaintError::PayloadTooLarge(format!(
                "Plus de {MAX_COLUMNS} colonnes"
            )));
        }
    }
    if total > MAX_ROWS {
        return Err(too_many_rows());
    }
    if tables.len() > MAX_DATASETS {
        return Err(bad("Trop de feuilles ou de listes dans le fichier"));
    }
    if tables.is_empty() {
        return Err(bad("Aucune ligne de données trouvée"));
    }
    Ok((format, tables))
}

// ============================================================================
// TEXTE
// ============================================================================

/// UTF-8 (avec ou sans marque), UTF-16 avec marque, sinon Windows-1252 (sur-ensemble usuel
/// d'ISO-8859-1 des exports Windows).
pub fn decode(bytes: &[u8]) -> Result<String, MaintError> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(rest.to_vec()).map_err(|_| bad("Encodage UTF-8 invalide"));
    }
    for (mark, little) in [([0xFF, 0xFE], true), ([0xFE, 0xFF], false)] {
        if let Some(rest) = bytes.strip_prefix(&mark) {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| {
                    if little {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .collect();
            return String::from_utf16(&units).map_err(|_| bad("Encodage UTF-16 invalide"));
        }
    }
    if bytes.contains(&0) {
        return Err(MaintError::UnsupportedMediaType(
            "Fichier binaire non reconnu".into(),
        ));
    }
    Ok(match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes.iter().map(|&b| windows_1252(b)).collect(),
    })
}

fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// Séparateur le plus fréquent de la première ligne, hors guillemets.
pub fn detect_delimiter(text: &str) -> char {
    let mut counts = [(';', 0usize), ('\t', 0), (',', 0), ('|', 0)];
    let mut quoted = false;
    // Les lignes vides (ou faites des seuls séparateurs) précédant les en-têtes sont sautées.
    let start = text
        .find(|c: char| !c.is_whitespace() && !matches!(c, ';' | ',' | '|'))
        .map(|first| text[..first].rfind('\n').map_or(0, |end| end + 1))
        .unwrap_or(0);
    for c in text[start..].chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' if !quoted => break,
            _ if !quoted => {
                if let Some(entry) = counts.iter_mut().find(|(d, _)| *d == c) {
                    entry.1 += 1;
                }
            }
            _ => {}
        }
    }
    let mut best = (';', 0);
    for entry in counts {
        if entry.1 > best.1 {
            best = entry;
        }
    }
    best.0
}

/// Ligne lue et son numéro dans le fichier d'origine.
type Numbered = (usize, Vec<String>);

fn parse_csv(text: &str, delimiter: char) -> Result<Vec<Numbered>, MaintError> {
    let mut rows: Vec<Numbered> = Vec::new();
    let (mut line, mut started) = (1usize, 1usize);
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut length = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' {
            line += 1;
        }
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
                continue;
            }
        } else if c == '"' && field.chars().all(|c| c.is_whitespace() && c != delimiter) {
            // Des espaces avant le guillemet ouvrant ne font pas partie de la cellule.
            field.clear();
            quoted = true;
            continue;
        } else if c == delimiter {
            row.push(std::mem::take(&mut field));
            length = 0;
            if row.len() > MAX_COLUMNS {
                return Err(MaintError::PayloadTooLarge(format!(
                    "Plus de {MAX_COLUMNS} colonnes"
                )));
            }
            continue;
        } else if c == '\r' {
            continue;
        } else if c == '\n' {
            row.push(std::mem::take(&mut field));
            length = 0;
            rows.push((started, std::mem::take(&mut row)));
            started = line;
            if rows.len() > MAX_ROWS + 1 {
                return Err(too_many_rows());
            }
            continue;
        }
        field.push(c);
        length += 1;
        if length > MAX_CELL_CHARS {
            return Err(bad("Cellule trop longue ou guillemet non fermé"));
        }
    }
    if quoted {
        return Err(bad("Guillemet non fermé dans le fichier CSV"));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push((started, row));
    }
    Ok(rows)
}

fn read_csv(name: &str, text: &str) -> Result<Table, MaintError> {
    let rows = parse_csv(text, detect_delimiter(text))?;
    Ok(table(name, rows))
}

/// Première ligne non vide en en-têtes ; les lignes entièrement vides sont ignorées.
fn table(name: &str, rows: Vec<Numbered>) -> Table {
    let mut iter = rows.into_iter();
    let mut headers: Vec<String> = Vec::new();
    let mut first_line = 2;
    for (line, row) in iter.by_ref() {
        if row.iter().any(|c| !clean(c).is_empty()) {
            headers = row.iter().map(|c| clean(c)).collect();
            first_line = line + 1;
            break;
        }
    }
    while headers.last().is_some_and(String::is_empty) {
        headers.pop();
    }
    unique_headers(&mut headers);
    let (lines, rows): (Vec<usize>, Vec<Vec<String>>) = iter
        .map(|(line, mut row)| {
            row.resize(headers.len(), String::new());
            (line, row)
        })
        .filter(|(_, row)| row.iter().any(|c| !clean(c).is_empty()))
        .unzip();
    Table {
        name: name.to_string(),
        headers,
        first_line: lines.first().copied().unwrap_or(first_line),
        rows,
        lines,
    }
}

/// Deux colonnes de même titre (ou sans titre) resteraient confondues dans les rejets.
fn unique_headers(headers: &mut [String]) {
    let mut seen = std::collections::HashSet::new();
    for (index, header) in headers.iter_mut().enumerate() {
        if header.is_empty() {
            *header = format!("Colonne {}", index + 1);
        }
        let base = header.clone();
        let mut n = 2;
        while !seen.insert(header.clone()) {
            *header = format!("{base} ({n})");
            n += 1;
        }
    }
}

// ============================================================================
// CLASSEURS
// ============================================================================

/// Refuse une archive dont le contenu décompressé serait démesuré (bombe zip).
fn check_zip(bytes: &[u8]) -> Result<(), MaintError> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| bad("Classeur illisible"))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(bad("Classeur refusé : trop d'éléments internes"));
    }
    let mut total = 0u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index_raw(index)
            .map_err(|_| bad("Classeur illisible"))?;
        total = total.saturating_add(entry.size());
    }
    if total > MAX_UNZIPPED_BYTES {
        return Err(MaintError::PayloadTooLarge(
            "Classeur refusé : contenu décompressé démesuré".into(),
        ));
    }
    Ok(())
}

fn excel_date(value: chrono::NaiveDateTime) -> String {
    if value.time() == chrono::NaiveTime::MIN {
        value.format("%Y-%m-%d").to_string()
    } else {
        value.format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

fn number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

fn cell_ref(value: &DataRef<'_>) -> String {
    match value {
        DataRef::Int(v) => v.to_string(),
        DataRef::Float(v) => number(*v),
        DataRef::String(v) => v.clone(),
        DataRef::SharedString(v) => (*v).to_string(),
        DataRef::Bool(v) => v.to_string(),
        DataRef::DateTime(v) => v.as_datetime().map(excel_date).unwrap_or_default(),
        DataRef::DateTimeIso(v) => v.clone(),
        _ => String::new(),
    }
}

fn cell(value: &Data) -> String {
    match value {
        Data::Int(v) => v.to_string(),
        Data::Float(v) => number(*v),
        Data::String(v) => v.clone(),
        Data::Bool(v) => v.to_string(),
        Data::DateTime(v) => v.as_datetime().map(excel_date).unwrap_or_default(),
        Data::DateTimeIso(v) => v.clone(),
        _ => String::new(),
    }
}

fn clip(value: String) -> String {
    if value.len() > MAX_CELL_CHARS {
        value.chars().take(MAX_CELL_CHARS).collect()
    } else {
        value
    }
}

/// Lecture cellule par cellule : les dimensions annoncées par le fichier ne servent jamais à
/// réserver de mémoire.
fn read_xlsx(bytes: &[u8]) -> Result<Vec<Table>, MaintError> {
    check_zip(bytes)?;
    let mut workbook: calamine::Xlsx<_> =
        calamine::Xlsx::new(Cursor::new(bytes)).map_err(|_| bad("Classeur XLSX illisible"))?;
    let names = workbook.sheet_names();
    if names.len() > MAX_DATASETS {
        return Err(bad("Trop de feuilles dans le classeur"));
    }
    let mut tables = Vec::new();
    let mut total_cells = 0usize;
    for name in names {
        let mut reader = workbook
            .worksheet_cells_reader(&name)
            .map_err(|_| bad("Feuille illisible"))?;
        let mut rows: std::collections::BTreeMap<u32, Vec<String>> = Default::default();
        while let Some(found) = reader.next_cell().map_err(|_| bad("Cellule illisible"))? {
            let (row, column) = found.get_position();
            let value = cell_ref(found.get_value());
            if value.is_empty() {
                continue;
            }
            if column as usize >= MAX_COLUMNS {
                return Err(MaintError::PayloadTooLarge(format!(
                    "Plus de {MAX_COLUMNS} colonnes"
                )));
            }
            total_cells += 1;
            if total_cells > 2_000_000 {
                return Err(too_many_rows());
            }
            let target = rows.entry(row).or_default();
            if target.len() <= column as usize {
                target.resize(column as usize + 1, String::new());
            }
            target[column as usize] = clip(value);
            if rows.len() > MAX_ROWS + 1 {
                return Err(too_many_rows());
            }
        }
        let numbered = rows
            .into_iter()
            .map(|(index, row)| (index as usize + 1, row))
            .collect();
        tables.push(table(&name, numbered));
    }
    Ok(tables)
}

fn read_xls(bytes: &[u8]) -> Result<Vec<Table>, MaintError> {
    let mut workbook: calamine::Xls<_> =
        calamine::Xls::new(Cursor::new(bytes)).map_err(|_| bad("Classeur XLS illisible"))?;
    let mut tables = Vec::new();
    for name in workbook.sheet_names() {
        let range = workbook
            .worksheet_range(&name)
            .map_err(|_| bad("Feuille illisible"))?;
        if range.height() > MAX_ROWS + 1 || range.width() > MAX_COLUMNS {
            return Err(too_many_rows());
        }
        let first = range.start().map(|s| s.0 as usize).unwrap_or(0);
        let rows = range
            .rows()
            .enumerate()
            .map(|(index, row)| {
                (
                    first + index + 1,
                    row.iter().map(|c| clip(cell(c))).collect(),
                )
            })
            .collect();
        tables.push(table(&name, rows));
    }
    Ok(tables)
}

// ============================================================================
// JSON
// ============================================================================

fn scalar(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => clip(s.clone()),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        other => clip(other.to_string()),
    }
}

/// Une liste d'objets ; les objets imbriqués sur un niveau donnent des colonnes « parent.champ ».
fn json_table(name: &str, items: &[Value]) -> Result<Table, MaintError> {
    if items.len() > MAX_ROWS {
        return Err(too_many_rows());
    }
    let mut headers: Vec<String> = Vec::new();
    let mut index = std::collections::HashMap::new();
    let mut records = Vec::with_capacity(items.len());
    for item in items {
        let object = item
            .as_object()
            .ok_or_else(|| bad("JSON : une liste d'objets est attendue"))?;
        let mut record = Vec::new();
        for (key, value) in object {
            match value.as_object() {
                Some(nested) => {
                    for (child, value) in nested {
                        record.push((format!("{key}.{child}"), scalar(value)));
                    }
                }
                None => record.push((key.clone(), scalar(value))),
            }
        }
        for (key, _) in &record {
            if !index.contains_key(key) {
                if headers.len() >= MAX_COLUMNS {
                    return Err(MaintError::PayloadTooLarge(format!(
                        "Plus de {MAX_COLUMNS} colonnes"
                    )));
                }
                index.insert(key.clone(), headers.len());
                headers.push(key.clone());
            }
        }
        records.push(record);
    }
    let rows: Vec<Vec<String>> = records
        .into_iter()
        .map(|record| {
            let mut row = vec![String::new(); headers.len()];
            for (key, value) in record {
                row[index[&key]] = value;
            }
            row
        })
        .collect();
    Ok(Table {
        name: name.to_string(),
        headers,
        lines: (1..=rows.len()).collect(),
        rows,
        first_line: 1,
    })
}

fn read_json(text: &str) -> Result<Vec<Table>, MaintError> {
    let value: Value = serde_json::from_str(text).map_err(|_| bad("JSON invalide"))?;
    match &value {
        Value::Array(items) => Ok(vec![json_table("données", items)?]),
        Value::Object(map) => {
            let lists: Vec<_> = map
                .iter()
                .filter_map(|(k, v)| v.as_array().map(|a| (k, a)))
                .collect();
            if lists.is_empty() || lists.len() > MAX_DATASETS {
                return Err(bad(
                    "JSON : une ou plusieurs listes d'objets sont attendues",
                ));
            }
            lists
                .into_iter()
                .filter(|(_, a)| !a.is_empty())
                .map(|(name, items)| json_table(name, items))
                .collect()
        }
        _ => Err(bad("JSON : une liste d'objets est attendue")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_latin1_point_virgule_et_guillemets() {
        let bytes = b"Code;D\xe9signation;Note\nP1;\"Pompe; \xe0 huile\";\"dit \"\"A\"\"\"\n\n";
        let (format, tables) = read("parc.csv", bytes).unwrap();
        assert_eq!(format, "csv");
        assert_eq!(tables[0].headers, ["Code", "Désignation", "Note"]);
        assert_eq!(tables[0].rows, [["P1", "Pompe; à huile", "dit \"A\""]]);
    }

    #[test]
    fn utf16_tabulation() {
        let text = "a\tb\n1\t2\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let (_, tables) = read("x.txt", &bytes).unwrap();
        assert_eq!(tables[0].rows, [["1", "2"]]);
    }

    #[test]
    fn json_multi_listes() {
        let (format, tables) = read(
            "export.json",
            br#"{"equipments":[{"code":"A","site":{"name":"Lyon"}}],"parts":[],"version":2}"#,
        )
        .unwrap();
        assert_eq!(format, "json");
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].headers, ["code", "site.name"]);
    }

    #[test]
    fn fichiers_hostiles_refuses() {
        assert!(read("a.csv", b"").is_err());
        assert!(read("a.csv", b"a;b\n\"non ferme;1\n").is_err());
        assert!(read("a.exe", b"MZ\x90\x00\x03").is_err());
        assert!(read("a.xlsx", b"PK\x03\x04tronque").is_err());
        let many = format!("a\n{}", "1\n".repeat(MAX_ROWS + 1));
        assert!(matches!(
            read("a.csv", many.as_bytes()),
            Err(MaintError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn bombe_zip_refusee() {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("xl/workbook.xml", options).unwrap();
        let block = vec![0u8; 1024 * 1024];
        for _ in 0..101 {
            writer.write_all(&block).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        assert!(bytes.len() < MAX_FILE_BYTES);
        assert!(matches!(
            read("bombe.xlsx", &bytes),
            Err(MaintError::PayloadTooLarge(_))
        ));
    }
}
