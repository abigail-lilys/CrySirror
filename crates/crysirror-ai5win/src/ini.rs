//! The settings file of a game, `AI5WIN.INI` and its relatives.

/// Sections, keys and values in the order of the file. Values are raw bytes,
/// because translated games changed their encoding.
#[derive(Clone, Debug, Default)]
pub struct Ini(Vec<(String, String, Vec<u8>)>);

fn plain(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim().to_ascii_uppercase()
}
/// Without blanks and quotes around it.
fn value(b: &[u8]) -> &[u8] {
    let b = b.trim_ascii();
    match b {
        [q @ (b'"' | b'\''), inside @ .., end] if q == end => inside,
        _ => b,
    }
}

impl Ini {
    pub fn read(data: &[u8]) -> Self {
        let mut section = String::new();
        let mut out = Vec::new();
        for line in data.split(|&b| b == b'\n') {
            let line = line.trim_ascii();
            match line.first() {
                None | Some(b';' | b'#') => {}
                Some(b'[') => {
                    let end = line.iter().position(|&b| b == b']').unwrap_or(line.len());
                    section = plain(&line[1..end]);
                }
                _ => {
                    if let Some(at) = line.iter().position(|&b| b == b'=') {
                        let mut v = &line[at + 1..];
                        // A remark needs a blank in front.
                        if let Some(end) = v
                            .windows(2)
                            .position(|w| w[0].is_ascii_whitespace() && w[1] == b';')
                        {
                            v = &v[..end];
                        }
                        out.push((section.clone(), plain(&line[..at]), value(v).to_vec()));
                    }
                }
            }
        }
        Self(out)
    }
    /// Take a value in the place of the ones that the key had.
    pub fn set(&mut self, section: &[u8], key: &[u8], v: &[u8]) {
        let (section, key) = (plain(section), plain(key));
        self.0.retain(|e| e.0 != section || e.1 != key);
        self.0.push((section, key, v.trim_ascii().to_vec()));
    }
    /// The text of a file that reads as the same settings.
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (section, key, v) in &self.0 {
            out.extend(format!("[{section}]\r\n{key}=\"").into_bytes());
            out.extend_from_slice(v);
            out.extend_from_slice(b"\"\r\n");
        }
        out
    }
    /// The last value of a key. Sections and keys are in capitals.
    pub fn get(&self, section: &str, key: &str) -> Option<&[u8]> {
        self.all(section, key).pop()
    }
    pub fn all(&self, section: &str, key: &str) -> Vec<&[u8]> {
        let own = |e: &&(String, String, Vec<u8>)| e.0 == section && e.1 == key && !e.2.is_empty();
        self.0.iter().filter(own).map(|e| &e.2[..]).collect()
    }
    pub fn number(&self, section: &str, key: &str) -> Option<i32> {
        let v = plain(self.get(section, key)?);
        let end = v
            .char_indices()
            .position(|(i, c)| !(c.is_ascii_digit() || i == 0 && c == '-'))
            .unwrap_or(v.len());
        v[..end].parse().ok()
    }
    /// The first of several places that holds the key.
    pub fn first(&self, keys: &[(&str, &str)]) -> Option<&[u8]> {
        keys.iter().find_map(|(s, k)| self.get(s, k))
    }
    pub fn first_number(&self, keys: &[(&str, &str)]) -> Option<i32> {
        keys.iter().find_map(|(s, k)| self.number(s, k))
    }
    /// All numbers, with their sections and keys.
    pub fn numbers(&self) -> impl Iterator<Item = (String, String, i32)> {
        let number = |e: &(String, String, Vec<u8>)| {
            Some((e.0.clone(), e.1.clone(), plain(&e.2).parse().ok()?))
        };
        self.0.iter().filter_map(number)
    }
    /// Sections that name a file, with its name.
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        let own = |e: &&(String, String, Vec<u8>)| matches!(&e.1[..], "FILE" | "ARCHIVE");
        self.0.iter().filter(own).map(|e| (&e.0[..], &e.2[..]))
    }
    pub fn has_section(&self, section: &str) -> bool {
        self.0.iter().any(|(s, ..)| s == section)
    }
}
