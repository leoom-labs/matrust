use super::*;
fn query(folder: &Path, text: &str) -> Query {
    Query {
        folder: folder.to_owned(),
        text: text.into(),
        match_case: true,
        subfolders: false,
    }
}
fn limits() -> Limits {
    Limits {
        files: 20,
        entries: 30,
        read: 4096,
        results: 20,
        output: 32768,
        depth: 3,
    }
}

#[test]
fn literal_unicode_fold_returns_original_offsets_and_cr_lf_bom_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unicode.m");
    let body = "first=a+b;\r\nK=a+b;\rΣ=1; σ=2; ς=3;\nlast=a+b;";
    fs::write(&path, format!("\u{feff}{body}")).unwrap();
    let cancel = AtomicBool::new(false);
    let found = scan(&query(dir.path(), "a+b"), &cancel).unwrap();
    assert_eq!(
        found.hits.iter().map(|h| h.line).collect::<Vec<_>>(),
        vec![1, 2, 4]
    );
    for hit in &found.hits {
        assert_eq!(&body[hit.bytes.clone()], "a+b");
        verify(hit, &cancel).unwrap();
    }
    let mut folded = query(dir.path(), "k");
    folded.match_case = false;
    let hit = scan(&folded, &cancel).unwrap().hits.remove(0);
    assert_eq!(&body[hit.bytes], "K");
    assert_eq!(hit.line, 2);
    folded.text = "σ".into();
    let found = scan(&folded, &cancel).unwrap();
    assert_eq!(found.hits.len(), 3);
    assert_eq!(
        found
            .hits
            .iter()
            .map(|h| &body[h.bytes.clone()])
            .collect::<Vec<_>>(),
        vec!["Σ", "σ", "ς"]
    );
    folded.match_case = true;
    assert_eq!(scan(&folded, &cancel).unwrap().hits.len(), 1);
}

#[test]
fn skipped_types_subfolder_choice_limits_and_cancel_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("nested")).unwrap();
    fs::write(dir.path().join("one.m"), "hit hit hit").unwrap();
    fs::write(dir.path().join("nested/two.txt"), "hit").unwrap();
    fs::write(dir.path().join("binary.m"), [0u8, 1, 2]).unwrap();
    fs::write(dir.path().join("invalid.txt"), [255u8]).unwrap();
    fs::write(dir.path().join("data.csv"), "hit").unwrap();
    let file = File::create(dir.path().join("large.m")).unwrap();
    file.set_len((MAX_FILE + 1) as u64).unwrap();
    drop(file);
    let cancel = AtomicBool::new(false);
    let mut q = query(dir.path(), "hit");
    let direct = scan_limited(&q, &cancel, limits()).unwrap();
    assert_eq!(direct.hits.len(), 3);
    assert_eq!(direct.counts.binary, 2);
    assert_eq!(direct.counts.oversized, 1);
    assert_eq!(direct.counts.unsupported, 1);
    assert!(direct.truncated.is_none());
    q.subfolders = true;
    assert_eq!(scan_limited(&q, &cancel, limits()).unwrap().hits.len(), 4);
    let mut bound = limits();
    bound.results = 2;
    let partial = scan_limited(&q, &cancel, bound).unwrap();
    assert_eq!(partial.hits.len(), 2);
    assert_eq!(partial.truncated, Some("result limit"));
    let mut direct_query = q.clone();
    direct_query.subfolders = false;
    let mut bound = limits();
    bound.output = 1;
    assert_eq!(
        scan_limited(&direct_query, &cancel, bound)
            .unwrap()
            .truncated,
        Some("result limit")
    );
    let mut bound = limits();
    bound.entries = 1;
    assert_eq!(
        scan_limited(&q, &cancel, bound).unwrap().truncated,
        Some("directory-entry limit")
    );
    let mut bound = limits();
    bound.files = 0;
    assert_eq!(
        scan_limited(&q, &cancel, bound).unwrap().truncated,
        Some("file limit")
    );
    let mut bound = limits();
    bound.read = 1;
    assert_eq!(
        scan_limited(&q, &cancel, bound).unwrap().truncated,
        Some("cumulative read limit")
    );
    let mut bound = limits();
    bound.depth = 0;
    let shallow = scan_limited(&q, &cancel, bound).unwrap();
    assert_eq!(shallow.hits.len(), 3);
    assert_eq!(shallow.counts.depth, 1);
    assert_eq!(shallow.truncated, Some("subfolder depth limit"));
    cancel.store(true, Ordering::Relaxed);
    assert!(scan(&q, &cancel).is_err());
}

#[test]
fn verify_rejects_same_length_replacement_and_query_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.m");
    fs::write(&path, "needle=7;").unwrap();
    let cancel = AtomicBool::new(false);
    let q = query(dir.path(), "needle");
    let results = scan(&q, &cancel).unwrap();
    verify(&results.hits[0], &cancel).unwrap();
    fs::write(&path, "change=7;").unwrap();
    assert!(
        verify(&results.hits[0], &cancel)
            .unwrap_err()
            .contains("changed")
    );
    for text in [String::new(), "x".repeat(257), "x\ny".into()] {
        assert!(scan(&query(dir.path(), &text), &cancel).is_err());
    }
    fs::remove_file(path).unwrap();
    assert!(verify(&results.hits[0], &cancel).is_err());
}

#[test]
fn scripts_the_editor_opens_are_searched_with_offsets_into_the_opened_text() {
    let dir = tempfile::tempdir().unwrap();
    // Windows-1252 "% café – needle" and a page break: both open in the editor.
    fs::write(dir.path().join("a.m"), b"% caf\xe9 \x96 needle\r\nx=1;").unwrap();
    fs::write(dir.path().join("b.m"), "x=1;\n\u{c}% needle\n").unwrap();
    // Neither of these opens as a script.
    fs::write(dir.path().join("c.txt"), b"caf\xe9 needle").unwrap();
    fs::write(dir.path().join("d.m"), b"needle\0").unwrap();
    let cancel = AtomicBool::new(false);
    let found = scan(&query(dir.path(), "needle"), &cancel).unwrap();
    assert_eq!(found.hits.len(), 2);
    assert_eq!(found.counts.binary, 2);
    for hit in &found.hits {
        let opened = matrust::files::read_script(&hit.path).unwrap();
        assert_eq!(&opened[hit.bytes.clone()], "needle");
        assert_eq!(opened.len(), hit.text_len);
        assert_eq!(blake3::hash(opened.as_bytes()), hit.text_digest);
        assert!(!hit.context.chars().any(char::is_control));
        verify(hit, &cancel).unwrap();
    }
    assert_eq!(found.hits[0].context, "% café – needle");
    assert_eq!((found.hits[0].line, found.hits[1].line), (1, 2));
    // 1252 bytes that grow past the decoded limit cannot open, so are not hits.
    let mut grown = b"needle ".to_vec();
    grown.resize(MAX_FILE - 1, 0xe9);
    fs::write(dir.path().join("a.m"), grown).unwrap();
    assert!(matrust::files::read_script(&dir.path().join("a.m")).is_err());
    let found = scan(&query(dir.path(), "needle"), &cancel).unwrap();
    assert_eq!((found.hits.len(), found.counts.unreadable), (1, 1));
}

#[test]
fn whole_text_scan_keeps_line_numbers_and_line_bounded_context() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lines.m");
    let body = "\r\r\nαβ hit hit\n\n\rhit\r\n\r\nend hit";
    fs::write(&path, body).unwrap();
    let cancel = AtomicBool::new(false);
    let found = scan(&query(dir.path(), "hit"), &cancel).unwrap();
    assert_eq!(
        found
            .hits
            .iter()
            .map(|h| (h.line, h.context.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (3, "αβ hit hit"),
            (3, "αβ hit hit"),
            (6, "hit"),
            (8, "end hit")
        ]
    );
    assert!(found.hits.iter().all(|h| &body[h.bytes.clone()] == "hit"));
    // A full-size single line reaches the result limit with bounded contexts.
    fs::write(&path, "é hit ".repeat(MAX_FILE / 7)).unwrap();
    let found = scan(&query(dir.path(), "hit"), &cancel).unwrap();
    assert_eq!(found.hits.len(), MAX_RESULTS);
    assert_eq!(found.truncated, Some("result limit"));
    assert!(
        found
            .hits
            .iter()
            .all(|h| h.line == 1 && h.context.chars().count() <= 162)
    );
}

#[cfg(unix)]
#[test]
fn linked_descendants_are_skipped_but_selected_linked_parent_is_allowed() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let external = dir.path().join("external");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&external).unwrap();
    fs::write(root.join("own.m"), "hit").unwrap();
    fs::write(external.join("foreign.m"), "hit").unwrap();
    symlink(&external, root.join("linked")).unwrap();
    symlink(external.join("foreign.m"), root.join("linked.m")).unwrap();
    let selected = dir.path().join("selected");
    symlink(&root, &selected).unwrap();
    let mut q = query(&selected, "hit");
    q.subfolders = true;
    let result = scan(&q, &AtomicBool::new(false)).unwrap();
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.counts.linked, 2);
}

#[cfg(windows)]
#[test]
fn windows_reparse_attribute_is_excluded_when_a_link_can_be_created() {
    use std::os::windows::fs::symlink_file;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("own.m");
    fs::write(&path, "hit").unwrap();
    let link = dir.path().join("linked.m");
    match symlink_file(&path, &link) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(1314) => return, // OS privilege unavailable, no link-coverage claim.
        Err(e) => panic!("create test link: {e}"),
    }
    assert!(linked(&fs::symlink_metadata(&link).unwrap()));
    let result = scan(&query(dir.path(), "hit"), &AtomicBool::new(false)).unwrap();
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.counts.linked, 1);
}

#[test]
fn folded_literals_keep_original_offsets_digests_and_nonoverlapping_hits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("find.m");
    let cancel = AtomicBool::new(false);
    for (body, needle) in [
        ("AaAaA\r\nAa\rAA\naa", "aA"),
        ("a+B A+b A.b", "A+b"),
        ("K k K", "K"),
        ("K k", "K"),
        ("s S ſ", "s"),
    ] {
        let raw = format!("\u{feff}{body}");
        fs::write(&path, &raw).unwrap();
        let mut q = query(dir.path(), needle);
        q.match_case = false;
        let expected = matcher(&q)
            .unwrap()
            .find_iter(body)
            .map(|m| m.range())
            .collect::<Vec<_>>();
        let found = scan(&q, &cancel).unwrap();
        assert_eq!(
            found
                .hits
                .iter()
                .map(|h| h.bytes.clone())
                .collect::<Vec<_>>(),
            expected
        );
        for hit in found.hits {
            assert_eq!(hit.raw_digest, blake3::hash(raw.as_bytes()));
            assert_eq!(hit.text_digest, blake3::hash(body.as_bytes()));
            assert_eq!(
                hit.context,
                body.replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .lines()
                    .nth(hit.line - 1)
                    .unwrap()
            );
            verify(&hit, &cancel).unwrap();
        }
    }
}

#[test]
fn sparse_folded_hits_after_long_utf8_spans_keep_lines_and_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.m");
    let cancel = AtomicBool::new(false);
    let mut q = query(dir.path(), "skip");
    q.match_case = false;
    for (separator, word) in [("\n", "SkIp"), ("\r\n", "ſKip"), ("\r", "SKIP")] {
        let prefix = format!("% café – ł{separator}").repeat(6000);
        let body = format!("{prefix}{word} {word}{separator}{prefix}{word}");
        fs::write(&path, &body).unwrap();
        let found = scan(&q, &cancel).unwrap();
        assert_eq!(found.hits.len(), 3);
        for (hit, line) in found.hits.iter().zip([6001, 6001, 12002]) {
            assert_eq!(hit.line, line);
            assert_eq!(&body[hit.bytes.clone()], word);
            assert_eq!(hit.raw_digest, hit.text_digest);
            assert_eq!(
                hit.context,
                if line == 6001 {
                    format!("{word} {word}")
                } else {
                    word.to_owned()
                }
            );
            verify(hit, &cancel).unwrap();
        }
    }
}

#[test]
fn last_file_can_use_the_entire_read_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last.m");
    let cancel = AtomicBool::new(false);
    let q = query(dir.path(), "needle");
    // Exact-fit, including a final full read chunk and an empty file.
    for size in [0, 6, 65_536, 65_537, MAX_FILE] {
        let body = if size == 0 {
            String::new()
        } else {
            format!("{}needle", "x".repeat(size - 6))
        };
        fs::write(&path, &body).unwrap();
        let mut bound = limits();
        bound.read = size;
        let full = scan_limited(&q, &cancel, bound).unwrap();
        assert_eq!(full.truncated, None);
        assert_eq!(full.counts.read_bytes, size);
        assert_eq!(full.counts.files, 1);
        assert_eq!(full.hits.len(), usize::from(size != 0));
        if size != 0 {
            verify(&full.hits[0], &cancel).unwrap();
            let mut bound = limits();
            bound.read = size - 1;
            let short = scan_limited(&q, &cancel, bound).unwrap();
            assert_eq!(short.truncated, Some("cumulative read limit"));
            assert!(short.hits.is_empty());
            assert_eq!(short.counts.read_bytes, 0);
        }
    }
}

#[test]
fn file_and_result_limits_use_sorted_siblings_in_each_folder() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["z", "c", "a", "b"] {
        let folder = dir.path().join(name);
        fs::create_dir(&folder).unwrap();
        for file in ["z.m", "b.m", "a.m"] {
            fs::write(folder.join(file), "needle").unwrap();
        }
    }
    let cancel = AtomicBool::new(false);
    let mut q = query(dir.path(), "needle");
    q.subfolders = true;
    for (files, results, reason) in [(4, 12, "file limit"), (12, 4, "result limit")] {
        let bound = Limits {
            files,
            results,
            ..limits()
        };
        let found = scan_limited(&q, &cancel, bound).unwrap();
        assert_eq!(found.truncated, Some(reason));
        let paths: Vec<_> = found
            .hits
            .iter()
            .map(|h| h.path.strip_prefix(&*h.root).unwrap())
            .collect();
        assert_eq!(paths, ["a/a.m", "a/b.m", "a/z.m", "b/a.m"].map(Path::new));
    }
}
