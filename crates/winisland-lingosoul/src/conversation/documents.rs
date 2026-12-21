// Modified by MOSS-dev-code, 2026-12;
//! Plain-text extraction for document attachments.
//!
//! PDF text layers, Office Open XML (DOCX, XLSX, PPTX) and OpenDocument (ODT, ODS, ODP)
//! packages are read without executing macros or scripts and without writing anything to
//! disk. Archive entries and output text are bounded, and the extracted text is plain data
//! that the caller wraps as untrusted user content.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Path;

use pdf_extract::{Document as PdfDocument, PlainTextOutput, output_doc_page};
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use zip::ZipArchive;
use zip::result::ZipError;

const MIB: u64 = 1024 * 1024;
const MAX_FILE_BYTES: u64 = 32 * MIB;
const MAX_ENTRY_BYTES: u64 = 8 * MIB;
const MAX_TOTAL_BYTES: u64 = 64 * MIB;
const MAX_OUTPUT_CHARS: usize = 32_000;

const EMPTY_OFFICE_NOTE: &str = "No extractable text was found in this document; it may contain only images, charts, or unsupported content.";
const EMPTY_PDF_NOTE: &str = "The PDF has no extractable text layer; it may be a scanned or image-only document. Only the file metadata is available.";

pub(super) struct Document {
    pub text: String,
    pub note: Option<String>,
}

/// Extracts text from a document attachment. `extension` is the lowercase file extension.
pub(super) fn extract(path: &Path, extension: &str) -> Result<Document, String> {
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    match extension.as_str() {
        "pdf" => extract_pdf(path),
        "docx" => extract_docx(path),
        "xlsx" => extract_xlsx(path),
        "pptx" => extract_pptx(path),
        "odt" => extract_odf(path, OdfKind::Text),
        "ods" => extract_odf(path, OdfKind::Spreadsheet),
        "odp" => extract_odf(path, OdfKind::Presentation),
        other => Err(format!(
            "Unsupported document format (.{other}); only PDF, DOCX, XLSX, PPTX, ODT, ODS and ODP are extracted"
        )),
    }
}

fn read_document(path: &Path, label: &str) -> Result<Vec<u8>, String> {
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("Cannot open the {label}: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("The {label} attachment is not a regular file"));
    }
    if metadata.len() == 0 {
        return Err(format!("The {label} file is empty"));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(format!(
            "The {label} is {}; the extraction limit is {}",
            mib_text(metadata.len()),
            mib_text(MAX_FILE_BYTES)
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("Cannot read the {label}: {error}"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "The {label} is {}; the extraction limit is {}",
            mib_text(bytes.len() as u64),
            mib_text(MAX_FILE_BYTES)
        ));
    }
    Ok(bytes)
}

fn mib_text(bytes: u64) -> String {
    if bytes >= MIB {
        if bytes.is_multiple_of(MIB) {
            format!("{} MiB", bytes / MIB)
        } else {
            format!("{:.1} MiB", bytes as f64 / MIB as f64)
        }
    } else if bytes >= 1024 {
        if bytes.is_multiple_of(1024) {
            format!("{} KiB", bytes / 1024)
        } else {
            format!("{:.1} KiB", bytes as f64 / 1024.0)
        }
    } else {
        format!("{bytes} bytes")
    }
}

fn clip(error: impl std::fmt::Display) -> String {
    let text = error.to_string();
    let mut clipped: String = text.chars().take(300).collect();
    if text.chars().count() > 300 {
        clipped.push('…');
    }
    clipped
}

fn finish(raw: String, mut notes: Vec<String>, empty_note: &str) -> Document {
    let mut text = clean_text(&raw);
    if text.is_empty() {
        notes.push(empty_note.to_owned());
    } else if text.chars().count() > MAX_OUTPUT_CHARS {
        text = text.chars().take(MAX_OUTPUT_CHARS).collect();
        push_truncation_note(&mut notes);
    }
    Document {
        text,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
    }
}

fn push_truncation_note(notes: &mut Vec<String>) {
    if !notes
        .iter()
        .any(|existing| existing.starts_with("The extracted text was truncated"))
    {
        notes.push(format!(
            "The extracted text was truncated to the first {MAX_OUTPUT_CHARS} characters."
        ));
    }
}

/// Collapses control characters and repeated blank lines while keeping paragraph and cell shape.
fn clean_text(input: &str) -> String {
    let mut normalized = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '\r' => {}
            '\n' | '\t' => normalized.push(character),
            character if character.is_control() => normalized.push(' '),
            character => normalized.push(character),
        }
    }
    let mut output = String::with_capacity(normalized.len());
    let mut blank_lines = 0usize;
    for line in normalized.split('\n') {
        let line = line.trim_end_matches([' ', '\t']);
        if line.trim().is_empty() {
            blank_lines += 1;
            continue;
        }
        if !output.is_empty() {
            output.push('\n');
            if blank_lines > 0 {
                output.push('\n');
            }
        }
        blank_lines = 0;
        let mut previous_tab = false;
        for character in line.chars() {
            if character == '\t' {
                if !previous_tab {
                    while output.ends_with(' ') {
                        output.pop();
                    }
                    output.push('\t');
                }
                previous_tab = true;
            } else {
                output.push(character);
                previous_tab = false;
            }
        }
    }
    output
}

fn push_break(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with([' ', '\n', '\t']) {
        out.push(' ');
    }
}

fn push_cell(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\t') {
        out.push('\t');
    }
}

fn local_name(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&byte| byte == b':') {
        Some(index) => &name[index + 1..],
        None => name,
    }
}

fn attribute_value(element: &BytesStart<'_>, name: &str) -> Option<String> {
    for attribute in element.attributes().with_checks(false).flatten() {
        if local_name(attribute.key.as_ref()) == name.as_bytes() {
            return attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned());
        }
    }
    None
}

/// Reads a namespace-prefixed relationship id such as `r:id`, skipping a plain `id`.
fn relationship_value(element: &BytesStart<'_>) -> Option<String> {
    for attribute in element.attributes().with_checks(false).flatten() {
        let key = attribute.key.as_ref();
        if local_name(key) == b"id" && key.contains(&b':') {
            return attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned());
        }
    }
    None
}

fn parse_xml(bytes: &[u8], mut handle: impl FnMut(Event<'_>)) -> Result<(), String> {
    let mut reader = Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    let mut depth = 0usize;
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Eof) => {
                if depth > 0 {
                    return Err(format!(
                        "unexpected end of XML with {depth} unclosed elements"
                    ));
                }
                return Ok(());
            }
            Ok(event) => {
                match &event {
                    Event::Start(_) => depth += 1,
                    Event::End(_) => depth = depth.saturating_sub(1),
                    _ => {}
                }
                handle(event);
            }
            Err(error) => return Err(error.to_string()),
        }
        buffer.clear();
    }
}

/// Text nodes that contain only formatting whitespace between pretty-printed elements.
fn is_formatting_whitespace(event: &Event<'_>) -> bool {
    let bytes: &[u8] = match event {
        Event::Text(text) => text,
        Event::CData(data) => data,
        _ => return false,
    };
    bytes.iter().all(u8::is_ascii_whitespace)
        && bytes.iter().any(|byte| matches!(byte, b'\n' | b'\r'))
}

fn append_event_text(out: &mut String, event: &Event<'_>) {
    match event {
        Event::Text(text) => {
            if let Ok(decoded) = text.xml10_content() {
                out.push_str(&decoded);
            }
        }
        Event::CData(data) => {
            if let Ok(decoded) = data.xml10_content() {
                out.push_str(&decoded);
            }
        }
        Event::GeneralRef(reference) => {
            if let Ok(Some(character)) = reference.resolve_char_ref() {
                out.push(character);
                return;
            }
            if let Ok(name) = reference.decode() {
                match name.as_ref() {
                    "amp" => out.push('&'),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "quot" => out.push('"'),
                    "apos" => out.push('\''),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn natural_key(name: &str) -> (String, u64) {
    let stem = name.strip_suffix(".xml").unwrap_or(name);
    let digits = stem.chars().rev().take_while(char::is_ascii_digit).count();
    let split = stem.len() - digits;
    let (prefix, number) = stem.split_at(split);
    (prefix.to_owned(), number.parse().unwrap_or(u64::MAX))
}

fn resolve_target(base: &str, target: &str) -> Option<String> {
    let target = target.trim().replace('\\', "/");
    let target = target.trim_start_matches('/');
    if target.is_empty() || target.split('/').any(|part| part == "..") {
        return None;
    }
    if target.starts_with(&format!("{base}/")) {
        Some(target.to_owned())
    } else {
        Some(format!("{base}/{target}"))
    }
}

fn open_archive(bytes: Vec<u8>, label: &str) -> Result<ZipArchive<Cursor<Vec<u8>>>, String> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|error| {
        format!(
            "The {label} is not a valid ZIP-based document; it may be encrypted, password-protected, or saved in an older binary format ({}).",
            clip(error)
        )
    })
}

#[derive(Default)]
struct ZipBudget {
    total: u64,
}

fn read_part(
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
    name: &str,
    budget: &mut ZipBudget,
    notes: &mut Vec<String>,
) -> Result<Option<Vec<u8>>, String> {
    let entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(error) => {
            return Err(format!(
                "The document part {name} could not be opened: {}",
                clip(error)
            ));
        }
    };
    let declared = entry.size();
    let remaining = MAX_TOTAL_BYTES.saturating_sub(budget.total);
    let limit = MAX_ENTRY_BYTES.min(remaining);
    if limit == 0 {
        return Err(format!(
            "The document exceeds the archive extraction budget of {}",
            mib_text(MAX_TOTAL_BYTES)
        ));
    }
    let mut bytes = Vec::new();
    let mut limited = entry.take(limit.saturating_add(1));
    limited.read_to_end(&mut bytes).map_err(|error| {
        format!(
            "The document part {name} could not be extracted; it may be encrypted or damaged ({})",
            clip(error)
        )
    })?;
    let mut truncated = false;
    if bytes.len() as u64 > limit {
        bytes.truncate(limit as usize);
        truncated = true;
    }
    if declared > bytes.len() as u64 {
        truncated = true;
    }
    budget.total = budget.total.saturating_add(bytes.len() as u64);
    if truncated {
        notes.push(format!(
            "The document part {name} was truncated at the archive extraction limit ({} per part, {} in total).",
            mib_text(MAX_ENTRY_BYTES),
            mib_text(MAX_TOTAL_BYTES)
        ));
    }
    Ok(Some(bytes))
}

fn read_relationships(
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
    part: &str,
    base: &str,
    budget: &mut ZipBudget,
    notes: &mut Vec<String>,
) -> Result<HashMap<String, String>, String> {
    let mut targets = HashMap::new();
    let Some(bytes) = read_part(archive, part, budget, notes)? else {
        return Ok(targets);
    };
    let result = parse_xml(&bytes, |event| {
        if let Event::Start(element) | Event::Empty(element) = &event
            && element.local_name().as_ref() == b"Relationship"
            && let (Some(id), Some(target)) = (
                attribute_value(element, "Id"),
                attribute_value(element, "Target"),
            )
            && let Some(path) = resolve_target(base, &target)
        {
            targets.insert(id, path);
        }
    });
    if let Err(error) = result {
        notes.push(format!(
            "The relationship part {part} could not be fully read ({}).",
            clip(error)
        ));
    }
    Ok(targets)
}

fn extract_pdf(path: &Path) -> Result<Document, String> {
    let bytes = read_document(path, "PDF")?;
    let mut document = PdfDocument::load_mem(&bytes).map_err(|error| {
        format!(
            "The PDF could not be read; it may be damaged or not a valid PDF ({}).",
            clip(error)
        )
    })?;
    if document.is_encrypted()
        && let Err(error) = document.decrypt("")
    {
        return Err(format!(
            "The PDF is encrypted or password-protected, so its text cannot be extracted ({}).",
            clip(error)
        ));
    }
    let pages: Vec<u32> = document.get_pages().keys().copied().collect();
    let mut notes = Vec::new();
    let mut text = String::new();
    let mut chars = 0usize;
    let mut stopped = false;
    for page in pages {
        if chars >= MAX_OUTPUT_CHARS {
            push_truncation_note(&mut notes);
            break;
        }
        let mut page_text = String::new();
        let outcome = {
            let mut output = PlainTextOutput::new(&mut page_text);
            output_doc_page(&document, &mut output, page)
        };
        if let Err(error) = outcome {
            if text.trim().is_empty() && page_text.trim().is_empty() {
                return Err(format!(
                    "The PDF text could not be extracted; the file may be damaged ({}).",
                    clip(error)
                ));
            }
            notes.push(format!(
                "Page {page} could not be fully read ({}).",
                clip(error)
            ));
            stopped = true;
        }
        if !page_text.trim().is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&page_text);
            chars += page_text.chars().count();
        }
        if stopped {
            break;
        }
    }
    Ok(finish(text, notes, EMPTY_PDF_NOTE))
}

fn extract_docx(path: &Path) -> Result<Document, String> {
    let bytes = read_document(path, "Word document")?;
    let mut archive = open_archive(bytes, "Word document")?;
    let mut budget = ZipBudget::default();
    let mut notes = Vec::new();
    let Some(part) = read_part(&mut archive, "word/document.xml", &mut budget, &mut notes)? else {
        return Err(
            "The Word document is missing its main content part (word/document.xml).".into(),
        );
    };
    let mut raw = String::new();
    let mut in_text = false;
    let mut in_tabs = false;
    let mut cell_depth = 0usize;
    let result = parse_xml(&part, |event| match &event {
        Event::Start(element) => match element.local_name().as_ref() {
            b"t" => in_text = true,
            b"tabs" => in_tabs = true,
            b"tc" => cell_depth += 1,
            _ => {}
        },
        Event::End(element) => match element.local_name().as_ref() {
            b"t" => in_text = false,
            b"tabs" => in_tabs = false,
            b"tc" => {
                cell_depth = cell_depth.saturating_sub(1);
                push_cell(&mut raw);
            }
            b"p" => {
                if cell_depth > 0 {
                    push_space(&mut raw);
                } else {
                    push_break(&mut raw);
                }
            }
            b"tr" => push_break(&mut raw),
            _ => {}
        },
        Event::Empty(element) => match element.local_name().as_ref() {
            b"tab" if !in_tabs => raw.push('\t'),
            b"br" | b"cr" => raw.push('\n'),
            _ => {}
        },
        Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) if in_text => {
            append_event_text(&mut raw, &event);
        }
        _ => {}
    });
    if let Err(error) = result {
        if raw.trim().is_empty() {
            return Err(format!(
                "The Word document text could not be read ({}).",
                clip(error)
            ));
        }
        notes.push(format!(
            "The Word document XML ended unexpectedly ({}); only the text before that point was kept.",
            clip(error)
        ));
    }
    Ok(finish(raw, notes, EMPTY_OFFICE_NOTE))
}

fn extract_xlsx(path: &Path) -> Result<Document, String> {
    let bytes = read_document(path, "Excel workbook")?;
    let mut archive = open_archive(bytes, "Excel workbook")?;
    let mut budget = ZipBudget::default();
    let mut notes = Vec::new();
    let mut sheets: Vec<(String, Option<String>)> = Vec::new();
    match read_part(&mut archive, "xl/workbook.xml", &mut budget, &mut notes)? {
        Some(part) => {
            let result = parse_xml(&part, |event| {
                if let Event::Start(element) | Event::Empty(element) = &event
                    && element.local_name().as_ref() == b"sheet"
                {
                    let name = attribute_value(element, "name").unwrap_or_default();
                    sheets.push((name, relationship_value(element)));
                }
            });
            if let Err(error) = result {
                notes.push(format!(
                    "The workbook metadata could not be fully read ({}).",
                    clip(error)
                ));
            }
        }
        None => notes.push(
            "The workbook part xl/workbook.xml is missing; worksheet parts were read directly."
                .into(),
        ),
    }
    let targets = read_relationships(
        &mut archive,
        "xl/_rels/workbook.xml.rels",
        "xl",
        &mut budget,
        &mut notes,
    )?;
    let mut parts: Vec<(String, String)> = Vec::new();
    for (name, relationship) in &sheets {
        if let Some(relationship) = relationship
            && let Some(target) = targets.get(relationship)
        {
            parts.push((name.clone(), target.clone()));
        }
    }
    if parts.is_empty() {
        let mut names: Vec<String> = archive
            .file_names()
            .filter(|name| name.starts_with("xl/worksheets/") && name.ends_with(".xml"))
            .map(str::to_owned)
            .collect();
        names.sort_by_key(|name| natural_key(name));
        for name in names {
            parts.push((String::new(), name));
        }
    }
    if parts.is_empty() {
        return Err("The Excel workbook contains no worksheet content.".into());
    }
    let shared = match read_part(
        &mut archive,
        "xl/sharedStrings.xml",
        &mut budget,
        &mut notes,
    )? {
        Some(part) => parse_shared_strings(&part, &mut notes),
        None => Vec::new(),
    };
    let mut raw = String::new();
    for (name, part_path) in &parts {
        let Some(part) = read_part(&mut archive, part_path, &mut budget, &mut notes)? else {
            notes.push(format!(
                "Worksheet part {part_path} is missing from the workbook."
            ));
            continue;
        };
        let mut sheet_text = String::new();
        let result = parse_sheet(&part, &shared, &mut sheet_text);
        if let Err(error) = result {
            if raw.trim().is_empty() && sheet_text.trim().is_empty() {
                return Err(format!(
                    "Worksheet {part_path} could not be read ({}).",
                    clip(error)
                ));
            }
            notes.push(format!(
                "Worksheet {part_path} ended unexpectedly ({}); only the rows before that point were kept.",
                clip(error)
            ));
        }
        if !sheet_text.trim().is_empty() {
            if !raw.is_empty() {
                raw.push('\n');
            }
            let name = name.trim();
            if !name.is_empty() {
                raw.push_str("Sheet: ");
                raw.push_str(name);
                raw.push('\n');
            }
            raw.push_str(&sheet_text);
        }
        if raw.chars().count() >= MAX_OUTPUT_CHARS {
            push_truncation_note(&mut notes);
            break;
        }
    }
    Ok(finish(raw, notes, EMPTY_OFFICE_NOTE))
}

fn parse_shared_strings(bytes: &[u8], notes: &mut Vec<String>) -> Vec<String> {
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_item = false;
    let mut in_text = false;
    let mut skip_depth = 0usize;
    let result = parse_xml(bytes, |event| match &event {
        Event::Start(element) => match element.local_name().as_ref() {
            b"si" => {
                in_item = true;
                current.clear();
            }
            b"rPh" => skip_depth += 1,
            b"t" if in_item && skip_depth == 0 => in_text = true,
            _ => {}
        },
        Event::End(element) => match element.local_name().as_ref() {
            b"t" => in_text = false,
            b"rPh" => skip_depth = skip_depth.saturating_sub(1),
            b"si" if in_item => {
                strings.push(std::mem::take(&mut current));
                in_item = false;
            }
            _ => {}
        },
        Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) if in_text && skip_depth == 0 => {
            append_event_text(&mut current, &event);
        }
        _ => {}
    });
    if let Err(error) = result {
        notes.push(format!(
            "The shared string table ended unexpectedly ({}); some cell text may be missing.",
            clip(error)
        ));
    }
    strings
}

fn cell_value(kind: &str, raw: &str, shared: &[String]) -> String {
    let value = match kind {
        "s" => raw
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|index| shared.get(index))
            .cloned()
            .unwrap_or_default(),
        _ => raw.to_owned(),
    };
    value
        .chars()
        .map(|character| match character {
            '\r' | '\n' | '\t' => ' ',
            character if character.is_control() => ' ',
            character => character,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn parse_sheet(bytes: &[u8], shared: &[String], out: &mut String) -> Result<(), String> {
    let mut in_cell = false;
    let mut cell_type = String::new();
    let mut cell_text = String::new();
    let mut in_value = false;
    let mut in_inline = false;
    let mut in_text = false;
    let mut row_cells: Vec<String> = Vec::new();
    parse_xml(bytes, |event| match &event {
        Event::Start(element) => match element.local_name().as_ref() {
            b"row" => row_cells.clear(),
            b"c" => {
                in_cell = true;
                cell_type.clear();
                cell_text.clear();
                if let Some(kind) = attribute_value(element, "t") {
                    cell_type.push_str(kind.trim());
                }
            }
            b"v" if in_cell => in_value = true,
            b"is" if in_cell => in_inline = true,
            b"t" if in_inline => in_text = true,
            _ => {}
        },
        Event::End(element) => match element.local_name().as_ref() {
            b"v" => in_value = false,
            b"t" => in_text = false,
            b"is" => in_inline = false,
            b"c" => {
                if in_cell {
                    row_cells.push(cell_value(&cell_type, &cell_text, shared));
                    in_cell = false;
                    cell_text.clear();
                }
            }
            b"row" => {
                if row_cells.iter().any(|cell| !cell.is_empty()) {
                    out.push_str(&row_cells.join("\t"));
                    out.push('\n');
                }
                row_cells.clear();
            }
            _ => {}
        },
        Event::Empty(element) => {
            if element.local_name().as_ref() == b"c" {
                row_cells.push(String::new());
            }
        }
        Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) if in_value || in_text => {
            append_event_text(&mut cell_text, &event);
        }
        _ => {}
    })
}

fn extract_pptx(path: &Path) -> Result<Document, String> {
    let bytes = read_document(path, "PowerPoint presentation")?;
    let mut archive = open_archive(bytes, "PowerPoint presentation")?;
    let mut budget = ZipBudget::default();
    let mut notes = Vec::new();
    let mut slide_ids: Vec<String> = Vec::new();
    if let Some(part) = read_part(
        &mut archive,
        "ppt/presentation.xml",
        &mut budget,
        &mut notes,
    )? {
        let result = parse_xml(&part, |event| {
            if let Event::Start(element) | Event::Empty(element) = &event
                && element.local_name().as_ref() == b"sldId"
                && let Some(id) = relationship_value(element)
            {
                slide_ids.push(id);
            }
        });
        if let Err(error) = result {
            notes.push(format!(
                "The presentation metadata could not be fully read ({}).",
                clip(error)
            ));
        }
    }
    let targets = read_relationships(
        &mut archive,
        "ppt/_rels/presentation.xml.rels",
        "ppt",
        &mut budget,
        &mut notes,
    )?;
    let mut slides: Vec<String> = Vec::new();
    for id in &slide_ids {
        if let Some(target) = targets.get(id) {
            slides.push(target.clone());
        }
    }
    if slides.is_empty() {
        let mut names: Vec<String> = archive
            .file_names()
            .filter(|name| {
                name.strip_prefix("ppt/slides/").is_some_and(|rest| {
                    rest.starts_with("slide") && rest.ends_with(".xml") && !rest.contains('/')
                })
            })
            .map(str::to_owned)
            .collect();
        names.sort_by_key(|name| natural_key(name));
        slides = names;
    }
    let mut raw = String::new();
    for (index, slide) in slides.iter().enumerate() {
        let Some(part) = read_part(&mut archive, slide, &mut budget, &mut notes)? else {
            notes.push(format!(
                "Slide part {slide} is missing from the presentation."
            ));
            continue;
        };
        let mut slide_text = String::new();
        let mut in_text = false;
        let result = parse_xml(&part, |event| match &event {
            Event::Start(element) => {
                if element.local_name().as_ref() == b"t" {
                    in_text = true;
                }
            }
            Event::End(element) => match element.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => push_break(&mut slide_text),
                _ => {}
            },
            Event::Empty(element) => match element.local_name().as_ref() {
                b"br" => slide_text.push('\n'),
                b"tab" => slide_text.push('\t'),
                _ => {}
            },
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) if in_text => {
                append_event_text(&mut slide_text, &event);
            }
            _ => {}
        });
        if let Err(error) = result {
            if raw.trim().is_empty() && slide_text.trim().is_empty() {
                return Err(format!(
                    "Slide {slide} could not be read ({}).",
                    clip(error)
                ));
            }
            notes.push(format!(
                "Slide {} ended unexpectedly ({}); only the text before that point was kept.",
                index + 1,
                clip(error)
            ));
        }
        if !slide_text.trim().is_empty() {
            if !raw.is_empty() {
                raw.push_str("\n\n");
            }
            raw.push_str(&slide_text);
        }
        if raw.chars().count() >= MAX_OUTPUT_CHARS {
            push_truncation_note(&mut notes);
            break;
        }
    }
    Ok(finish(raw, notes, EMPTY_OFFICE_NOTE))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OdfKind {
    Text,
    Spreadsheet,
    Presentation,
}

fn is_odf_skip(name: &[u8]) -> bool {
    matches!(name, b"tracked-changes" | b"annotation" | b"index-body")
}

fn extract_odf(path: &Path, kind: OdfKind) -> Result<Document, String> {
    let label = match kind {
        OdfKind::Text => "OpenDocument text",
        OdfKind::Spreadsheet => "OpenDocument spreadsheet",
        OdfKind::Presentation => "OpenDocument presentation",
    };
    let bytes = read_document(path, label)?;
    let mut archive = open_archive(bytes, label)?;
    let mut budget = ZipBudget::default();
    let mut notes = Vec::new();
    if let Some(manifest) = read_part(
        &mut archive,
        "META-INF/manifest.xml",
        &mut budget,
        &mut notes,
    )? && manifest
        .windows(b"encryption-data".len())
        .any(|window| window == b"encryption-data")
    {
        return Err(format!(
            "The {label} is encrypted, so its text cannot be extracted"
        ));
    }
    let Some(part) = read_part(&mut archive, "content.xml", &mut budget, &mut notes)? else {
        return Err(format!("The {label} is missing its content.xml part"));
    };
    let mut raw = String::new();
    let mut skip_depth = 0usize;
    let mut cell_depth = 0usize;
    let result = parse_xml(&part, |event| match &event {
        Event::Start(element) => {
            let name = element.local_name();
            if is_odf_skip(name.as_ref()) {
                skip_depth += 1;
                return;
            }
            if skip_depth > 0 {
                return;
            }
            if name.as_ref() == b"table-cell" {
                cell_depth += 1;
            }
            if kind == OdfKind::Spreadsheet
                && name.as_ref() == b"table"
                && let Some(sheet) = attribute_value(element, "name")
            {
                let sheet = sheet.trim();
                if !sheet.is_empty() {
                    push_break(&mut raw);
                    raw.push_str("Sheet: ");
                    raw.push_str(sheet);
                    push_break(&mut raw);
                }
            }
        }
        Event::End(element) => {
            let name = element.local_name();
            if is_odf_skip(name.as_ref()) {
                skip_depth = skip_depth.saturating_sub(1);
                return;
            }
            if skip_depth > 0 {
                return;
            }
            match name.as_ref() {
                b"p" => {
                    if kind == OdfKind::Spreadsheet || cell_depth > 0 {
                        push_space(&mut raw);
                    } else {
                        push_break(&mut raw);
                    }
                }
                b"h" | b"list-item" => push_break(&mut raw),
                b"table-cell" => {
                    cell_depth = cell_depth.saturating_sub(1);
                    push_cell(&mut raw);
                }
                b"table-row" | b"table" => push_break(&mut raw),
                b"page" if !raw.is_empty() => {
                    push_break(&mut raw);
                    if !raw.ends_with("\n\n") {
                        raw.push('\n');
                    }
                }
                _ => {}
            }
        }
        Event::Empty(element) => {
            if skip_depth > 0 {
                return;
            }
            match element.local_name().as_ref() {
                b"tab" => raw.push('\t'),
                b"line-break" => push_break(&mut raw),
                b"s" => {
                    let count = attribute_value(element, "c")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, 16);
                    for _ in 0..count {
                        raw.push(' ');
                    }
                }
                _ => {}
            }
        }
        Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)
            if skip_depth == 0 && !is_formatting_whitespace(&event) =>
        {
            append_event_text(&mut raw, &event);
        }
        _ => {}
    });
    if let Err(error) = result {
        if raw.trim().is_empty() {
            return Err(format!(
                "The {label} text could not be read ({}).",
                clip(error)
            ));
        }
        notes.push(format!(
            "The {label} XML ended unexpectedly ({}); only the text before that point was kept.",
            clip(error)
        ));
    }
    Ok(finish(raw, notes, EMPTY_OFFICE_NOTE))
}
