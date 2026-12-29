//! Lazily initialized read-only lookup indices for static help pages,
//! supported function names, case-insensitive hints and MATLAB-only names.
use super::functions_table::FUNCTIONS;
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    hash::{BuildHasherDefault, Hasher},
    sync::OnceLock,
};

const FX_K: u64 = 0x517c_c1b7_2722_0a95;

/// Deterministic non-cryptographic hasher used only for static read-only tables
/// (`FUNCTIONS`, `functions.md`, `matlab-names.txt`).
#[derive(Default)]
pub(super) struct FastHasher(u64);

impl FastHasher {
    #[inline]
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(FX_K);
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let word = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
            self.mix(word);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let word = u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as u64;
            self.mix(word);
            bytes = &bytes[4..];
        }
        if bytes.len() >= 2 {
            let word = u16::from_ne_bytes(bytes[..2].try_into().unwrap()) as u64;
            self.mix(word);
            bytes = &bytes[2..];
        }
        if let Some(&b) = bytes.first() {
            self.mix(b as u64);
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.mix(i as u64);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.mix(i as u64);
    }
}

type FastHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;
type FastHashSet<T> = HashSet<T, BuildHasherDefault<FastHasher>>;

/// Visit every `## name` section in help markdown without copying, jumping
/// directly between `#` bytes via SIMD `memchr` (`str::find('#')`).
pub(super) fn visit_pages<'a>(text: &'a str, mut on_page: impl FnMut(&'a str, &'a str)) {
    let bytes = text.as_bytes();
    let mut current: Option<(&'a str, usize)> = None;
    let mut pos = 0;
    while let Some(rel) = text[pos..].find('#') {
        let at = pos + rel;
        if (at == 0 || bytes[at - 1] == b'\n') && bytes.get(at..at + 3) == Some(b"## ") {
            if let Some((name, start)) = current.take() {
                on_page(name, &text[start..at]);
            }
            let line_end = match text[at + 3..].find('\n') {
                Some(nl) => at + 3 + nl + 1,
                None => text.len(),
            };
            let heading = &text[at + 3..line_end];
            current = heading
                .split_whitespace()
                .next()
                .map(|name| (name, line_end));
            pos = line_end;
        } else {
            let mut next = at + 1;
            while next < bytes.len() && bytes[next] == b'#' {
                next += 1;
            }
            pos = next;
        }
    }
    if let Some((name, start)) = current {
        on_page(name, &text[start..]);
    }
}

pub(super) fn page_body(mut body: &str) -> &str {
    loop {
        match body.as_bytes().first() {
            Some(&b'\n') => body = &body[1..],
            Some(&b) if b > b' ' && b < 0x80 => break,
            None => break,
            _ => match body.split_once('\n') {
                Some((line, rest)) if line.trim().is_empty() => body = rest,
                _ => break,
            },
        }
    }
    body.trim_end()
}

#[derive(Clone, Copy)]
struct PageEntry {
    body: &'static str,
    summary: Option<&'static str>,
}

pub(super) struct PageIndex {
    pages: FastHashMap<&'static str, PageEntry>,
    /// Unique `pkg.Class` -> page entry (lowercase `pkg`, uppercase-initial `Class`).
    /// Ambiguous class names are stored as `None`.
    package_classes: FastHashMap<&'static str, Option<PageEntry>>,
    has_cr: bool,
}

impl PageIndex {
    pub(super) fn build(text: &'static str) -> Self {
        let mut pages = FastHashMap::with_capacity_and_hasher(3072, Default::default());
        let mut package_classes: FastHashMap<&'static str, Option<PageEntry>> =
            FastHashMap::with_capacity_and_hasher(64, Default::default());
        visit_pages(text, |name, raw_body| {
            if let Entry::Vacant(vacant) = pages.entry(name) {
                let body = page_body(raw_body);
                let entry = PageEntry {
                    body,
                    summary: body.lines().next(),
                };
                vacant.insert(entry);
                if let Some((pkg, class)) = name.split_once('.')
                    && class.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
                    && pkg.bytes().all(|b| b.is_ascii_lowercase())
                {
                    package_classes
                        .entry(class)
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some(entry));
                }
            }
        });
        let has_cr = text.find('\r').is_some();
        Self {
            pages,
            package_classes,
            has_cr,
        }
    }

    #[inline]
    fn format(&self, body: &str) -> String {
        if self.has_cr && body.find('\r').is_some() {
            body.replace('\r', "")
        } else {
            body.to_owned()
        }
    }

    #[inline]
    pub(super) fn contains(&self, name: &str) -> bool {
        self.pages.contains_key(name)
    }

    #[inline]
    pub(super) fn page(&self, name: &str) -> Option<String> {
        self.pages.get(name).map(|entry| self.format(entry.body))
    }

    #[inline]
    pub(super) fn summary(&self, name: &str) -> Option<&'static str> {
        self.pages.get(name).and_then(|entry| entry.summary)
    }

    #[inline]
    pub(super) fn package_class_page(&self, name: &str) -> Option<String> {
        if !name.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
            return None;
        }
        let entry = (*self.package_classes.get(name)?)?;
        Some(self.format(entry.body))
    }

    pub(super) fn member_page(&self, class: &str, method: &str) -> Option<String> {
        let len = class.len() + 1 + method.len();
        if len <= 128 {
            let mut buf = [0u8; 128];
            buf[..class.len()].copy_from_slice(class.as_bytes());
            buf[class.len()] = b'.';
            buf[class.len() + 1..len].copy_from_slice(method.as_bytes());
            if let Ok(key) = std::str::from_utf8(&buf[..len]) {
                return self.page(key);
            }
        }
        self.page(&format!("{class}.{method}"))
    }
}

pub(super) fn page_index(text: &'static str) -> &'static PageIndex {
    static INDEX: OnceLock<PageIndex> = OnceLock::new();
    INDEX.get_or_init(|| PageIndex::build(text))
}

pub(super) fn is_supported(name: &str) -> bool {
    static SUPPORTED: OnceLock<FastHashSet<&'static str>> = OnceLock::new();
    SUPPORTED
        .get_or_init(|| {
            let mut set =
                FastHashSet::with_capacity_and_hasher(FUNCTIONS.len(), Default::default());
            set.extend(FUNCTIONS.iter().copied());
            set
        })
        .contains(name)
}

struct SimilarIndex {
    by_lower: FastHashMap<Box<[u8]>, &'static str>,
    max_len: usize,
}

/// First entry in `FUNCTIONS` matching `name` ASCII-case-insensitively.
pub(super) fn similar_supported(name: &str) -> Option<&'static str> {
    static SIMILAR: OnceLock<SimilarIndex> = OnceLock::new();
    let index = SIMILAR.get_or_init(|| {
        let mut by_lower =
            FastHashMap::with_capacity_and_hasher(FUNCTIONS.len(), Default::default());
        let mut max_len = 0;
        for &f in FUNCTIONS {
            max_len = max_len.max(f.len());
            let lower: Box<[u8]> = f.bytes().map(|b| b.to_ascii_lowercase()).collect();
            by_lower.entry(lower).or_insert(f);
        }
        SimilarIndex { by_lower, max_len }
    });
    if name.len() > index.max_len {
        return None;
    }
    let mut stack = [0u8; 64];
    if name.len() <= stack.len() {
        for (dst, &src) in stack.iter_mut().zip(name.as_bytes()) {
            *dst = src.to_ascii_lowercase();
        }
        index.by_lower.get(&stack[..name.len()]).copied()
    } else {
        let lower: Vec<u8> = name.bytes().map(|b| b.to_ascii_lowercase()).collect();
        index.by_lower.get(lower.as_slice()).copied()
    }
}

pub(super) fn is_matlab_name(name: &str, text: &'static str) -> bool {
    static NAMES: OnceLock<FastHashSet<&'static str>> = OnceLock::new();
    NAMES
        .get_or_init(|| {
            let mut set = FastHashSet::with_capacity_and_hasher(1600, Default::default());
            for line in text.lines() {
                let trimmed = line.trim();
                if !trimmed.is_empty() && !trimmed.starts_with('#') {
                    set.insert(trimmed);
                }
            }
            set
        })
        .contains(name)
}
