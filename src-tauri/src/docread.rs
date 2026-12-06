//! Local document readers for `read-file-content`: PDF, Word (.docx) and Excel
//! (.xlsx) text, with no new crates.
//!
//! * `inflate` is a small RFC 1951 decoder (zlib streams included) used by PDF
//!   content streams and by ZIP entries.
//! * `zip_entries` reads the central directory of a ZIP container.
//! * `pdf_text` walks every Flate-compressed stream, keeps the ones that look
//!   like page content, and collects the text operators (`Tj`, `TJ`, `'`, `"`).
//!   Text is decoded as UTF-16 when the string starts with a BOM, otherwise as
//!   Windows-1252. PDFs whose text needs a custom `ToUnicode` CMap can come out
//!   garbled for non-Latin scripts; Latin text (the common case) is exact.
//! * `docx_text` and `xlsx_text` read `word/document.xml` and the first three
//!   worksheets through the shared strings table.

const MAX_OUT: usize = 64 * 1024 * 1024;

// ── inflate (RFC 1951) ──────────────────────────────────────────────────────

struct Bits<'a> { data: &'a [u8], pos: usize, bit: u32, nbits: u32 }

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Bits<'a> { Bits { data, pos: 0, bit: 0, nbits: 0 } }
    fn need(&mut self, n: u32) -> Option<u32> {
        while self.nbits < n {
            let byte = *self.data.get(self.pos)?;
            self.pos += 1;
            self.bit |= (byte as u32) << self.nbits;
            self.nbits += 8;
        }
        let value = self.bit & ((1u32 << n) - 1);
        self.bit >>= n;
        self.nbits -= n;
        Some(value)
    }
    fn align(&mut self) { self.bit = 0; self.nbits = 0; }
}

struct Huff { counts: [u16; 16], symbols: Vec<u16> }

impl Huff {
    fn new(lengths: &[u8]) -> Huff {
        let mut counts = [0u16; 16];
        for &len in lengths { counts[len as usize] += 1; }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for i in 1..16 { offsets[i] = offsets[i - 1] + counts[i - 1]; }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[offsets[len as usize] as usize] = symbol as u16;
                offsets[len as usize] += 1;
            }
        }
        Huff { counts, symbols }
    }
    fn decode(&self, bits: &mut Bits) -> Option<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=15 {
            code |= bits.need(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count { return Some(self.symbols[(index + (code - first)) as usize]); }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn codes(bits: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff) -> Option<()> {
    loop {
        let symbol = lit.decode(bits)? as usize;
        match symbol {
            0..=255 => out.push(symbol as u8),
            256 => return Some(()),
            257..=285 => {
                let idx = symbol - 257;
                let length = LEN_BASE[idx] as usize + bits.need(LEN_EXTRA[idx] as u32)? as usize;
                let dsym = dist.decode(bits)? as usize;
                if dsym >= 30 { return None; }
                let distance = DIST_BASE[dsym] as usize + bits.need(DIST_EXTRA[dsym] as u32)? as usize;
                if distance > out.len() { return None; }
                for _ in 0..length {
                    let byte = out[out.len() - distance];
                    out.push(byte);
                }
            }
            _ => return None,
        }
        if out.len() > MAX_OUT { return None; }
    }
}

/// Raw DEFLATE, or a zlib stream (2-byte header + adler32 trailer, both skipped).
pub fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut start = 0usize;
    if data.len() > 2 && (data[0] & 0x0f) == 8 && ((data[0] as u16) << 8 | data[1] as u16) % 31 == 0 {
        start = 2;
    }
    let mut bits = Bits::new(&data[start..]);
    let mut out = Vec::new();
    loop {
        let last = bits.need(1)?;
        let kind = bits.need(2)?;
        match kind {
            0 => {
                bits.align();
                let len = bits.need(16)? as usize;
                let _nlen = bits.need(16)?;
                for _ in 0..len { out.push(bits.need(8)? as u8); }
            }
            1 => {
                let mut lengths = [0u8; 288];
                for (i, slot) in lengths.iter_mut().enumerate() {
                    *slot = match i { 0..=143 => 8, 144..=255 => 9, 256..=279 => 7, _ => 8 };
                }
                let lit = Huff::new(&lengths);
                let dist = Huff::new(&[5u8; 30]);
                codes(&mut bits, &mut out, &lit, &dist)?;
            }
            2 => {
                let hlit = bits.need(5)? as usize + 257;
                let hdist = bits.need(5)? as usize + 1;
                let hclen = bits.need(4)? as usize + 4;
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut code_lengths = [0u8; 19];
                for &slot in ORDER.iter().take(hclen) { code_lengths[slot] = bits.need(3)? as u8; }
                let code_huff = Huff::new(&code_lengths);
                let mut lengths: Vec<u8> = Vec::with_capacity(hlit + hdist);
                while lengths.len() < hlit + hdist {
                    let sym = code_huff.decode(&mut bits)?;
                    match sym {
                        0..=15 => lengths.push(sym as u8),
                        16 => {
                            let prev = *lengths.last()?;
                            let repeat = 3 + bits.need(2)? as usize;
                            for _ in 0..repeat { lengths.push(prev); }
                        }
                        17 => { let repeat = 3 + bits.need(3)? as usize; for _ in 0..repeat { lengths.push(0); } }
                        18 => { let repeat = 11 + bits.need(7)? as usize; for _ in 0..repeat { lengths.push(0); } }
                        _ => return None,
                    }
                }
                let lit = Huff::new(&lengths[..hlit]);
                let dist = Huff::new(&lengths[hlit..]);
                codes(&mut bits, &mut out, &lit, &dist)?;
            }
            _ => return None,
        }
        if last == 1 { break; }
        if out.len() > MAX_OUT { return None; }
    }
    Some(out)
}

// ── zip ────────────────────────────────────────────────────────────────────

fn u16le(data: &[u8], at: usize) -> Option<u16> { Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?])) }
fn u32le(data: &[u8], at: usize) -> Option<u32> { Some(u32::from_le_bytes([*data.get(at)?, *data.get(at + 1)?, *data.get(at + 2)?, *data.get(at + 3)?])) }

/// Every file in a ZIP container: name → bytes (stored or deflated).
pub fn zip_entries(data: &[u8]) -> std::collections::HashMap<String, Vec<u8>> {
    let mut out = std::collections::HashMap::new();
    if data.len() < 22 { return out; }
    // End of central directory: search the last 64 KB backwards.
    let floor = data.len().saturating_sub(65_557);
    let mut eocd = None;
    for at in (floor..data.len().saturating_sub(3)).rev() {
        if data[at..at + 4] == [0x50, 0x4b, 0x05, 0x06] { eocd = Some(at); break; }
    }
    let Some(eocd) = eocd else { return out };
    let count = u16le(data, eocd + 10).unwrap_or(0) as usize;
    let mut at = u32le(data, eocd + 16).unwrap_or(0) as usize;
    for _ in 0..count {
        if data.get(at..at + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) { break; }
        let method = u16le(data, at + 10).unwrap_or(0);
        let compressed = u32le(data, at + 20).unwrap_or(0) as usize;
        let name_len = u16le(data, at + 28).unwrap_or(0) as usize;
        let extra_len = u16le(data, at + 30).unwrap_or(0) as usize;
        let comment_len = u16le(data, at + 32).unwrap_or(0) as usize;
        let local = u32le(data, at + 42).unwrap_or(0) as usize;
        let name = String::from_utf8_lossy(data.get(at + 46..at + 46 + name_len).unwrap_or(&[])).to_string();
        at += 46 + name_len + extra_len + comment_len;
        if data.get(local..local + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) { continue; }
        let l_name = u16le(data, local + 26).unwrap_or(0) as usize;
        let l_extra = u16le(data, local + 28).unwrap_or(0) as usize;
        let start = local + 30 + l_name + l_extra;
        let raw = data.get(start..start + compressed).unwrap_or(&[]);
        let bytes = match method {
            0 => raw.to_vec(),
            8 => match inflate(raw) { Some(b) => b, None => continue },
            _ => continue,
        };
        out.insert(name, bytes);
    }
    out
}

// ── shared text helpers ────────────────────────────────────────────────────

fn cp1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => HIGH[(byte - 0x80) as usize],
        0xa0..=0xff => byte as char,
        _ => byte as char,
    }
}

fn decode_pdf_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xfe && bytes[1] == 0xff {
        let units: Vec<u16> = bytes[2..].chunks(2).map(|c| if c.len() == 2 { u16::from_be_bytes([c[0], c[1]]) } else { c[0] as u16 }).collect();
        return String::from_utf16_lossy(&units);
    }
    bytes.iter().map(|b| cp1252(*b)).collect()
}

fn decode_entities(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else { out.push('&'); rest = &rest[1..]; continue };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), "apos" => Some('\''), "nbsp" => Some(' '),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32),
            _ if entity.starts_with('#') => entity[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => { out.push(c); rest = &rest[end + 1..]; }
            None => { out.push('&'); rest = &rest[1..]; }
        }
    }
    out.push_str(rest);
    out
}

// ── PDF ───────────────────────────────────────────────────────────────────

fn looks_like_content(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(&data[..data.len().min(4000)]);
    text.contains("BT") && (text.contains("Tj") || text.contains("TJ"))
}

fn pdf_content_text(stream: &[u8]) -> String {
    let mut out = String::new();
    let mut pending = String::new();
    let mut i = 0usize;
    let n = stream.len();
    let mut last_was_text = false;
    while i < n {
        let b = stream[i];
        match b {
            b'(' => {
                let mut depth = 1;
                let mut j = i + 1;
                let mut bytes = Vec::new();
                while j < n && depth > 0 {
                    match stream[j] {
                        b'\\' => {
                            j += 1;
                            match stream.get(j) {
                                Some(b'n') => bytes.push(b'\n'),
                                Some(b'r') => bytes.push(b'\r'),
                                Some(b't') => bytes.push(b'\t'),
                                Some(b'b') => bytes.push(8),
                                Some(b'f') => bytes.push(12),
                                Some(c @ b'0'..=b'7') => {
                                    let mut value = (*c - b'0') as u32;
                                    for _ in 0..2 {
                                        match stream.get(j + 1) {
                                            Some(d @ b'0'..=b'7') => { value = value * 8 + (*d - b'0') as u32; j += 1; }
                                            _ => break,
                                        }
                                    }
                                    bytes.push(value as u8);
                                }
                                Some(b'\n') => {}
                                Some(b'\r') => { if stream.get(j + 1) == Some(&b'\n') { j += 1; } }
                                Some(c) => bytes.push(*c),
                                None => {}
                            }
                            j += 1;
                        }
                        b'(' => { depth += 1; bytes.push(b'('); j += 1; }
                        b')' => { depth -= 1; if depth > 0 { bytes.push(b')'); } j += 1; }
                        c => { bytes.push(c); j += 1; }
                    }
                }
                pending.push_str(&decode_pdf_string(&bytes));
                i = j;
                last_was_text = false;
            }
            b'<' if stream.get(i + 1).map(|c| c.is_ascii_hexdigit()).unwrap_or(false) => {
                let mut j = i + 1;
                let mut hex = String::new();
                while j < n && stream[j] != b'>' { hex.push(stream[j] as char); j += 1; }
                let cleaned: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
                let mut bytes = Vec::new();
                let chars: Vec<char> = cleaned.chars().collect();
                for pair in chars.chunks(2) {
                    let s: String = pair.iter().collect();
                    if let Ok(v) = u8::from_str_radix(&s, 16) { bytes.push(v); }
                }
                pending.push_str(&decode_pdf_string(&bytes));
                i = j + 1;
                last_was_text = false;
            }
            b'[' => {
                // Array for TJ: strings inside belong to the same run; big gaps are spaces.
                i += 1;
                while i < n && stream[i] != b']' {
                    match stream[i] {
                        b'(' | b'<' => { /* handled by the outer loop on the next pass */ break }
                        c if c == b'-' || c.is_ascii_digit() => {
                            let mut j = i;
                            while j < n && (stream[j] == b'-' || stream[j] == b'.' || stream[j].is_ascii_digit()) { j += 1; }
                            let value = std::str::from_utf8(&stream[i..j]).ok().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                            if value < -120.0 { pending.push(' '); }
                            i = j;
                        }
                        _ => i += 1,
                    }
                }
                if i < n { i += 1; }
            }
            b'\r' | b'\n' | b' ' | b'\t' => i += 1,
            _ => {
                let mut j = i;
                while j < n && !b" \t\r\n()<>[]/".contains(&stream[j]) { j += 1; }
                let op = std::str::from_utf8(&stream[i..j]).unwrap_or("");
                match op {
                    "Tj" | "TJ" | "'" | "\"" => {
                        if op == "'" || op == "\"" { if !out.ends_with('\n') { out.push('\n'); } }
                        out.push_str(&pending);
                        pending.clear();
                        last_was_text = true;
                    }
                    "Td" | "TD" | "T*" => {
                        if last_was_text { out.push(' '); }
                        last_was_text = false;
                    }
                    "Tm" | "ET" => {
                        if !out.ends_with('\n') { out.push('\n'); }
                        last_was_text = false;
                    }
                    _ => {}
                }
                i = j;
            }
        }
    }
    out
}

/// Text of a PDF: every Flate stream that looks like page content.
pub fn pdf_text(data: &[u8]) -> Option<String> {
    let mut out = String::new();
    let mut at = 0usize;
    let mut pages = 0;
    while let Some(found) = find(&data[at..], b"stream") {
        let mut start = at + found + 6;
        if data.get(start) == Some(&b'\r') { start += 1; }
        if data.get(start) == Some(&b'\n') { start += 1; }
        let Some(end_rel) = find(&data[start..], b"endstream") else { break };
        let end = start + end_rel;
        at = end + 9;
        let mut chunk = &data[start..end];
        // Strip the EOL before endstream.
        while chunk.last().map(|c| *c == b'\n' || *c == b'\r').unwrap_or(false) { chunk = &chunk[..chunk.len() - 1]; }
        if chunk.is_empty() { continue; }
        let decoded = match inflate(chunk) { Some(d) => d, None => chunk.to_vec() };
        if !looks_like_content(&decoded) { continue; }
        let text = pdf_content_text(&decoded);
        if text.trim().is_empty() { continue; }
        pages += 1;
        out.push_str(text.trim_end());
        out.push_str("\n\n");
        if pages >= 400 { break; }
    }
    let text = out.trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() { return None; }
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ── Word (.docx) ──────────────────────────────────────────────────────────

fn xml_text(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        let text = &rest[..lt];
        if !text.is_empty() { out.push_str(&decode_entities(text)); }
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = &rest[lt + 1..lt + gt];
        let name = tag.trim_start_matches('/').split([' ', '/']).next().unwrap_or("");
        match name {
            "w:p" if !tag.starts_with('/') => {}
            "w:p" => out.push('\n'),
            "w:br" | "w:cr" => out.push('\n'),
            "w:tab" => out.push('\t'),
            "w:tc" => out.push('\t'),
            _ => {}
        }
        rest = &rest[lt + gt + 1..];
    }
    if !rest.is_empty() { out.push_str(&decode_entities(rest)); }
    out
}

pub fn docx_text(data: &[u8]) -> Option<String> {
    let files = zip_entries(data);
    let xml = files.get("word/document.xml")?;
    Some(xml_text(&String::from_utf8_lossy(xml)))
}

// ── Excel (.xlsx) ─────────────────────────────────────────────────────────

fn tag_texts(xml: &str, tag: &str) -> Vec<String> {
    let mut out = Vec::new();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut rest = xml;
    while let Some(at) = rest.find(&open) {
        let Some(start_end) = rest[at..].find('>') else { break };
        let content_start = at + start_end + 1;
        let Some(end) = rest[content_start..].find(&close) else { break };
        out.push(decode_entities(&rest[content_start..content_start + end]));
        rest = &rest[content_start + end + close.len()..];
    }
    out
}

fn shared_strings(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find("<si>") {
        let after = &rest[at + 4..];
        let Some(end) = after.find("</si>") else { break };
        let block = &after[..end];
        out.push(tag_texts(block, "t").join(""));
        rest = &after[end + 5..];
    }
    out
}

pub fn xlsx_text(data: &[u8]) -> Option<String> {
    let files = zip_entries(data);
    let shared = files.get("xl/sharedStrings.xml").map(|b| shared_strings(&String::from_utf8_lossy(b))).unwrap_or_default();
    let mut sheets: Vec<(String, Vec<u8>)> = files.iter()
        .filter(|(name, _)| name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml"))
        .map(|(name, bytes)| (name.clone(), bytes.clone()))
        .collect();
    sheets.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::new();
    for (name, bytes) in sheets.iter().take(3) {
        let xml = String::from_utf8_lossy(bytes);
        let mut lines: Vec<String> = Vec::new();
        let mut rest = xml.as_ref();
        while let Some(row_at) = rest.find("<row") {
            let Some(row_end) = rest[row_at..].find("</row>") else { break };
            let row = &rest[row_at..row_at + row_end];
            let mut cells: Vec<String> = Vec::new();
            let mut cell_rest = row;
            while let Some(cell_at) = cell_rest.find("<c ") {
                let Some(cell_end) = cell_rest[cell_at..].find("</c>") else { break };
                let cell = &cell_rest[cell_at..cell_at + cell_end];
                let kind = cell.split('t').nth(1).map(|s| s.trim_start_matches('=').split('"').nth(1).unwrap_or("").to_string()).unwrap_or_default();
                let raw = tag_texts(cell, "v").first().cloned().unwrap_or_default();
                let value = if kind == "s" {
                    raw.parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default()
                } else if kind == "inlineStr" {
                    tag_texts(cell, "t").join("")
                } else if kind == "b" {
                    if raw == "1" { "TRUE".into() } else { "FALSE".into() }
                } else {
                    raw
                };
                let flat = value.split_whitespace().collect::<Vec<_>>().join(" ");
                cells.push(if flat.contains(',') || flat.contains('"') { format!("\"{}\"", flat.replace('"', "\"\"")) } else { flat });
                cell_rest = &cell_rest[cell_at + cell_end + 4..];
            }
            if !cells.is_empty() { lines.push(cells.join(",")); }
            rest = &rest[row_at + row_end + 6..];
            if lines.len() >= 400 { break; }
        }
        if !lines.is_empty() {
            let short = name.rsplit('/').next().unwrap_or(name).trim_end_matches(".xml");
            out.push_str(&format!("# Sheet: {short}\n{}\n\n", lines.join("\n")));
        }
    }
    let text = out.trim_end().to_string();
    if text.is_empty() { None } else { Some(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflates_a_stored_block() {
        // zlib stream of "hello" (stored block)
        let data = [0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o', 0x1f, 0x54, 0x08, 0x9d];
        assert_eq!(inflate(&data).unwrap(), b"hello");
    }

    #[test]
    fn inflates_a_dynamic_huffman_stream() {
        // node: zlib.deflateSync("The quick brown fox jumps over the lazy dog. ".repeat(20))
        let hex = "789c0bc94855282ccd4cce56482aca2fcf5348cbaf50c82acd2d2856c82f4b2d5228c94855c849acaa5448c94fd7530819553caa785431b515030047a5431c";
        let bytes: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()).collect();
        let text = String::from_utf8(inflate(&bytes).unwrap()).unwrap();
        assert_eq!(text, "The quick brown fox jumps over the lazy dog. ".repeat(20));
    }

    /// A ZIP with stored (uncompressed) entries, enough to exercise zip_entries.
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        let local = |data: &[u8], name: &str| -> Vec<u8> {
            let mut h = Vec::new();
            h.extend_from_slice(&0x04034b50u32.to_le_bytes());
            h.extend_from_slice(&20u16.to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // stored
            h.extend_from_slice(&[0u8; 4]); // time + date
            h.extend_from_slice(&0u32.to_le_bytes()); // crc
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(name.as_bytes());
            h.extend_from_slice(data);
            h
        };
        for (name, data) in files {
            let offset = out.len() as u32;
            out.extend_from_slice(&local(data, name));
            central.extend_from_slice(&0x02014b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&[0u8; 4]);
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn reads_word_text() {
        let xml = br#"<w:document><w:body><w:p><w:r><w:t>Hello &amp; hi</w:t></w:r></w:p><w:p><w:r><w:t>second</w:t></w:r></w:p></w:body></w:document>"#;
        let data = zip(&[("word/document.xml", xml)]);
        let text = docx_text(&data).unwrap();
        assert_eq!(text.trim(), "Hello & hi\nsecond");
    }

    #[test]
    fn reads_excel_rows() {
        let shared = br#"<sst><si><t>Name</t></si><si><t>Ammi</t></si><si><t>City</t></si><si><t>Lahore</t></si></sst>"#;
        let sheet = br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>2</v></c></row><row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2" t="s"><v>3</v></c></row></sheetData></worksheet>"#;
        let data = zip(&[("xl/sharedStrings.xml", shared), ("xl/worksheets/sheet1.xml", sheet)]);
        let text = xlsx_text(&data).unwrap();
        assert!(text.contains("Name,City"), "{text}");
        assert!(text.contains("Ammi,Lahore"), "{text}");
    }

    #[test]
    fn reads_pdf_text() {
        let pdf = b"%PDF-1.4\n1 0 obj<</Length 30>>stream\nBT (Hello PDF) Tj ET\nendstream\nendobj\n%%EOF";
        assert_eq!(pdf_text(pdf).unwrap(), "Hello PDF");
    }
}
